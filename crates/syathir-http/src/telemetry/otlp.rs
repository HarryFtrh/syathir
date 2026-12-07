//! OpenTelemetry Protocol (OTLP/HTTP JSON v1) trace exporter & subscriber layer.
//!
//! Exports structured `tracing` spans using the standard OTLP/HTTP JSON format
//! (`POST /v1/traces`, `ExportTraceServiceRequest`) compatible with Jaeger, Grafana Tempo,
//! OpenTelemetry Collector, Honeycomb, and Datadog without heavyweight gRPC dependencies.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::Subscriber;
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::Layer;

/// Configuration for the OTLP/HTTP JSON trace exporter.
#[derive(Debug, Clone)]
pub struct OtlpConfig {
    /// Full OTLP HTTP traces endpoint (e.g. `"http://127.0.0.1:4318/v1/traces"`).
    pub endpoint: String,
    /// OpenTelemetry `service.name` resource attribute.
    pub service_name: String,
    /// OpenTelemetry `service.version` resource attribute.
    pub service_version: String,
    /// OpenTelemetry `deployment.environment` resource attribute.
    pub environment: String,
    /// Extra HTTP headers (e.g. `Authorization` or vendor API key headers).
    pub headers: HashMap<String, String>,
    /// Maximum spans buffered before an immediate HTTP batch flush.
    pub max_batch_size: usize,
    /// Periodic flush interval when batch size has not yet been reached.
    pub flush_interval: Duration,
}

impl Default for OtlpConfig {
    fn default() -> Self {
        Self {
            endpoint: "http://127.0.0.1:4318/v1/traces".to_string(),
            service_name: "syathir-app".to_string(),
            service_version: "0.1.0".to_string(),
            environment: "development".to_string(),
            headers: HashMap::new(),
            max_batch_size: 64,
            flush_interval: Duration::from_secs(5),
        }
    }
}

impl OtlpConfig {
    /// Create a new OTLP configuration targeting `endpoint` for `service_name`.
    pub fn new(endpoint: impl Into<String>, service_name: impl Into<String>) -> Self {
        let raw_endpoint = endpoint.into();
        let normalized = if raw_endpoint.ends_with("/v1/traces") {
            raw_endpoint
        } else {
            format!("{}/v1/traces", raw_endpoint.trim_end_matches('/'))
        };
        Self {
            endpoint: normalized,
            service_name: service_name.into(),
            ..Self::default()
        }
    }

    /// Construct `OtlpConfig` from standard OpenTelemetry environment variables if set.
    ///
    /// Reads `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` or `OTEL_EXPORTER_OTLP_ENDPOINT`,
    /// `OTEL_SERVICE_NAME` (or `APP_NAME`), and `APP_ENV`.
    pub fn from_env() -> Option<Self> {
        let endpoint = std::env::var("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT")
            .or_else(|_| std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT"))
            .ok()?;
        let service_name = std::env::var("OTEL_SERVICE_NAME")
            .or_else(|_| std::env::var("APP_NAME"))
            .unwrap_or_else(|_| "syathir-app".to_string());
        let env = std::env::var("APP_ENV").unwrap_or_else(|_| "production".to_string());
        Some(Self::new(endpoint, service_name).with_environment(env))
    }

    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.service_version = version.into();
        self
    }

    pub fn with_environment(mut self, environment: impl Into<String>) -> Self {
        self.environment = environment.into();
        self
    }

    pub fn with_header(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(key.into(), value.into());
        self
    }

    pub fn with_batch_size(mut self, max_batch_size: usize) -> Self {
        self.max_batch_size = max_batch_size.max(1);
        self
    }

    pub fn with_flush_interval(mut self, interval: Duration) -> Self {
        self.flush_interval = interval.max(Duration::from_millis(100));
        self
    }
}

/// Captured span record ready for OTLP/HTTP JSON serialization.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OtlpSpanData {
    /// 32-character lowercase hex W3C Trace ID (128-bit).
    pub trace_id: String,
    /// 16-character lowercase hex Span ID (64-bit).
    pub span_id: String,
    /// Optional 16-character lowercase hex Parent Span ID.
    pub parent_span_id: Option<String>,
    /// Span operation name.
    pub name: String,
    /// Rust module/target where the span originated.
    pub target: String,
    /// Start timestamp in nanoseconds since UNIX epoch.
    pub start_time_unix_nano: u128,
    /// End timestamp in nanoseconds since UNIX epoch.
    pub end_time_unix_nano: u128,
    /// Recorded span key-value attributes.
    pub attributes: HashMap<String, String>,
    /// Whether an error field or status was recorded on this span.
    pub is_error: bool,
}

/// Build an OpenTelemetry `ExportTraceServiceRequest` JSON payload conforming to OTLP/HTTP JSON v1.
pub fn build_otlp_json_payload(config: &OtlpConfig, spans: &[OtlpSpanData]) -> Value {
    let otlp_spans: Vec<Value> = spans
        .iter()
        .map(|s| {
            let mut attrs: Vec<Value> = s
                .attributes
                .iter()
                .map(|(k, v)| {
                    json!({
                        "key": k,
                        "value": { "stringValue": v }
                    })
                })
                .collect();
            attrs.push(json!({
                "key": "code.namespace",
                "value": { "stringValue": s.target }
            }));

            let status_code = if s.is_error { 2 } else { 1 }; // 1 = STATUS_CODE_OK, 2 = STATUS_CODE_ERROR
            let mut span_obj = serde_json::Map::new();
            span_obj.insert("traceId".to_string(), json!(s.trace_id));
            span_obj.insert("spanId".to_string(), json!(s.span_id));
            if let Some(parent) = &s.parent_span_id {
                span_obj.insert("parentSpanId".to_string(), json!(parent));
            }
            span_obj.insert("name".to_string(), json!(s.name));
            span_obj.insert("kind".to_string(), json!(2)); // SPAN_KIND_SERVER / INTERNAL
            span_obj.insert(
                "startTimeUnixNano".to_string(),
                json!(s.start_time_unix_nano.to_string()),
            );
            span_obj.insert(
                "endTimeUnixNano".to_string(),
                json!(s.end_time_unix_nano.to_string()),
            );
            span_obj.insert("attributes".to_string(), Value::Array(attrs));
            span_obj.insert("status".to_string(), json!({ "code": status_code }));
            Value::Object(span_obj)
        })
        .collect();

    json!({
        "resourceSpans": [
            {
                "resource": {
                    "attributes": [
                        { "key": "service.name", "value": { "stringValue": config.service_name } },
                        { "key": "service.version", "value": { "stringValue": config.service_version } },
                        { "key": "deployment.environment", "value": { "stringValue": config.environment } }
                    ]
                },
                "scopeSpans": [
                    {
                        "scope": {
                            "name": "syathir-telemetry",
                            "version": config.service_version
                        },
                        "spans": otlp_spans
                    }
                ]
            }
        ]
    })
}

/// Thread-safe in-memory span buffer for inspecting or asserting exported OTLP spans in tests.
#[derive(Debug, Clone, Default)]
pub struct OtlpSpanBuffer {
    spans: Arc<Mutex<Vec<OtlpSpanData>>>,
}

impl OtlpSpanBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, span: OtlpSpanData) {
        if let Ok(mut guard) = self.spans.lock() {
            guard.push(span);
        }
    }

    pub fn snapshot(&self) -> Vec<OtlpSpanData> {
        self.spans.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn len(&self) -> usize {
        self.spans.lock().map(|g| g.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.spans.lock() {
            guard.clear();
        }
    }
}

#[derive(Debug, Clone)]
struct ActiveSpanState {
    trace_id: String,
    span_id: String,
    parent_span_id: Option<String>,
    name: String,
    target: String,
    start_unix_nano: u128,
    attributes: HashMap<String, String>,
    is_error: bool,
}

struct SpanFieldVisitor<'a> {
    attributes: &'a mut HashMap<String, String>,
    trace_id_override: Option<String>,
    is_error: &'a mut bool,
}

impl Visit for SpanFieldVisitor<'_> {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "trace_id" && value.len() == 32 && value.chars().all(|c| c.is_ascii_hexdigit()) {
            self.trace_id_override = Some(value.to_ascii_lowercase());
        }
        if field.name() == "error" || (field.name() == "otel.status_code" && value.eq_ignore_ascii_case("ERROR")) {
            *self.is_error = true;
        }
        self.attributes.insert(field.name().to_string(), value.to_string());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        if field.name() == "error" && value {
            *self.is_error = true;
        }
        self.attributes.insert(field.name().to_string(), value.to_string());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        if field.name() == "http.status_code" && value >= 500 {
            *self.is_error = true;
        }
        self.attributes.insert(field.name().to_string(), value.to_string());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        if field.name() == "http.status_code" && value >= 500 {
            *self.is_error = true;
        }
        self.attributes.insert(field.name().to_string(), value.to_string());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "error" {
            *self.is_error = true;
        }
        self.attributes
            .insert(field.name().to_string(), format!("{value:?}"));
    }
}

static SPAN_COUNTER: AtomicU64 = AtomicU64::new(1);

fn now_unix_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn generate_trace_id_hex() -> String {
    format!("{:032x}", uuid::Uuid::new_v4().as_u128())
}

fn generate_span_id_hex(id: &Id) -> String {
    let seq = SPAN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mixed = id.into_u64().wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ seq;
    format!("{:016x}", mixed.max(1))
}

/// `tracing_subscriber::Layer` capturing spans and forwarding them to an OTLP exporter or buffer.
#[derive(Clone)]
pub struct OtlpLayer {
    sender: Option<mpsc::Sender<OtlpSpanData>>,
    buffer: Option<OtlpSpanBuffer>,
}

impl OtlpLayer {
    /// Create a layer backed by an in-memory [`OtlpSpanBuffer`] (ideal for unit/integration tests).
    pub fn with_buffer(buffer: OtlpSpanBuffer) -> Self {
        Self {
            sender: None,
            buffer: Some(buffer),
        }
    }

    /// Spawn a background OTLP/HTTP JSON batch exporter on the current Tokio runtime and return its [`OtlpLayer`].
    pub fn spawn_exporter(config: OtlpConfig) -> (Self, OtlpExporterHandle) {
        let (tx, mut rx) = mpsc::channel::<OtlpSpanData>(2048);
        let (flush_tx, mut flush_rx) = mpsc::channel::<tokio::sync::oneshot::Sender<()>>(8);

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default();

        tokio::spawn(async move {
            let mut batch = Vec::with_capacity(config.max_batch_size);
            let mut ticker = tokio::time::interval(config.flush_interval.max(Duration::from_millis(100)));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

            loop {
                tokio::select! {
                    maybe_span = rx.recv() => {
                        match maybe_span {
                            Some(span) => {
                                batch.push(span);
                                if batch.len() >= config.max_batch_size {
                                    send_otlp_batch(&client, &config, &mut batch).await;
                                }
                            }
                            None => {
                                if !batch.is_empty() {
                                    send_otlp_batch(&client, &config, &mut batch).await;
                                }
                                break;
                            }
                        }
                    }
                    _ = ticker.tick() => {
                        if !batch.is_empty() {
                            send_otlp_batch(&client, &config, &mut batch).await;
                        }
                    }
                    Some(ack) = flush_rx.recv() => {
                        while let Ok(span) = rx.try_recv() {
                            batch.push(span);
                        }
                        if !batch.is_empty() {
                            send_otlp_batch(&client, &config, &mut batch).await;
                        }
                        let _ = ack.send(());
                    }
                }
            }
        });

        (
            Self {
                sender: Some(tx),
                buffer: None,
            },
            OtlpExporterHandle { flush_tx },
        )
    }
}

/// Handle allowing explicit flush of queued OTLP spans before process exit.
#[derive(Clone)]
pub struct OtlpExporterHandle {
    flush_tx: mpsc::Sender<tokio::sync::oneshot::Sender<()>>,
}

impl OtlpExporterHandle {
    /// Flush all buffered spans to the configured OTLP HTTP collector endpoint.
    pub async fn flush(&self) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        if self.flush_tx.send(tx).await.is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(10), rx).await;
        }
    }
}

async fn send_otlp_batch(
    client: &reqwest::Client,
    config: &OtlpConfig,
    batch: &mut Vec<OtlpSpanData>,
) {
    let payload = build_otlp_json_payload(config, batch);
    batch.clear();

    let mut req = client
        .post(&config.endpoint)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .json(&payload);

    for (k, v) in &config.headers {
        req = req.header(k, v);
    }

    let _ = req.send().await;
}

impl<S> Layer<S> for OtlpLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        // Ignore internal HTTP/TLS/runtime client spans (reqwest/hyper/h2/rustls) so the
        // OTLP exporter's own outbound POST requests never create an infinite self-amplifying span loop.
        let target = attrs.metadata().target();
        if target.starts_with("reqwest")
            || target.starts_with("hyper")
            || target.starts_with("h2")
            || target.starts_with("rustls")
            || target.starts_with("want")
            || target.starts_with("mio")
        {
            return;
        }

        let Some(span) = ctx.span(id) else {
            return;
        };

        let (inherited_trace_id, parent_span_id) = span
            .parent()
            .and_then(|parent| {
                parent
                    .extensions()
                    .get::<ActiveSpanState>()
                    .map(|p| (Some(p.trace_id.clone()), Some(p.span_id.clone())))
            })
            .unwrap_or((None, None));

        let mut attributes = HashMap::new();
        let mut is_error = false;
        let mut visitor = SpanFieldVisitor {
            attributes: &mut attributes,
            trace_id_override: None,
            is_error: &mut is_error,
        };
        attrs.record(&mut visitor);

        let trace_id = visitor
            .trace_id_override
            .or(inherited_trace_id)
            .unwrap_or_else(generate_trace_id_hex);

        let state = ActiveSpanState {
            trace_id,
            span_id: generate_span_id_hex(id),
            parent_span_id,
            name: span.name().to_string(),
            target: span.metadata().target().to_string(),
            start_unix_nano: now_unix_nanos(),
            attributes,
            is_error,
        };

        span.extensions_mut().insert(state);
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else {
            return;
        };
        let mut extensions = span.extensions_mut();
        if let Some(state) = extensions.get_mut::<ActiveSpanState>() {
            let mut visitor = SpanFieldVisitor {
                attributes: &mut state.attributes,
                trace_id_override: None,
                is_error: &mut state.is_error,
            };
            values.record(&mut visitor);
            if let Some(tid) = visitor.trace_id_override {
                state.trace_id = tid;
            }
        }
    }

    fn on_close(&self, id: Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(&id) else {
            return;
        };
        let maybe_state = span.extensions_mut().remove::<ActiveSpanState>();
        let Some(state) = maybe_state else {
            return;
        };

        let end_unix_nano = now_unix_nanos().max(state.start_unix_nano);
        let record = OtlpSpanData {
            trace_id: state.trace_id,
            span_id: state.span_id,
            parent_span_id: state.parent_span_id,
            name: state.name,
            target: state.target,
            start_time_unix_nano: state.start_unix_nano,
            end_time_unix_nano: end_unix_nano,
            attributes: state.attributes,
            is_error: state.is_error,
        };

        if let Some(buf) = &self.buffer {
            buf.push(record.clone());
        }
        if let Some(tx) = &self.sender {
            let _ = tx.try_send(record);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn test_otlp_layer_captures_parent_child_spans_and_builds_valid_otlp_json() {
        let buffer = OtlpSpanBuffer::new();
        let subscriber = tracing_subscriber::registry().with(OtlpLayer::with_buffer(buffer.clone()));

        tracing::subscriber::with_default(subscriber, || {
            let root = tracing::info_span!(
                "http.request",
                trace_id = "4bf92f3577b34da6a3ce929d0e0e4736",
                http.method = "POST",
                http.status_code = 201_u64
            );
            let _guard = root.enter();

            let child = tracing::info_span!("db.query", db.system = "postgresql");
            {
                let _child_guard = child.enter();
            }
        });

        let spans = buffer.snapshot();
        assert_eq!(spans.len(), 2);

        let child_span = &spans[0];
        let root_span = &spans[1];

        assert_eq!(child_span.name, "db.query");
        assert_eq!(root_span.name, "http.request");
        assert_eq!(root_span.trace_id, "4bf92f3577b34da6a3ce929d0e0e4736");
        // Child inherits W3C trace_id and links parent_span_id to root!
        assert_eq!(child_span.trace_id, root_span.trace_id);
        assert_eq!(
            child_span.parent_span_id.as_deref(),
            Some(root_span.span_id.as_str())
        );
        assert_eq!(root_span.attributes.get("http.method").map(String::as_str), Some("POST"));
        assert!(!root_span.is_error);

        let cfg = OtlpConfig::new("http://collector:4318", "checkout-api")
            .with_version("1.4.0")
            .with_environment("staging");
        let payload = build_otlp_json_payload(&cfg, &spans);

        assert_eq!(cfg.endpoint, "http://collector:4318/v1/traces");
        assert_eq!(
            payload["resourceSpans"][0]["resource"]["attributes"][0]["value"]["stringValue"],
            "checkout-api"
        );
        assert_eq!(
            payload["resourceSpans"][0]["scopeSpans"][0]["spans"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
}
