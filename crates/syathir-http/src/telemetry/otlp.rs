use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
#[cfg(feature = "otlp")]
use tokio::sync::mpsc;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::Subscriber;
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::Layer;

/// Configuration options for `OtlpConfig` in otlp.
#[derive(Clone)]
pub struct OtlpConfig {
    pub endpoint: String,

    pub service_name: String,

    pub service_version: String,

    pub environment: String,

    pub headers: HashMap<String, String>,

    pub max_batch_size: usize,

    pub flush_interval: Duration,

    pub timeout: Duration,

    pub channel_capacity: usize,
}

impl fmt::Debug for OtlpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redacted_headers: HashMap<&str, &str> = self
            .headers
            .keys()
            .map(|k| (k.as_str(), "[REDACTED]"))
            .collect();
        f.debug_struct("OtlpConfig")
            .field("endpoint", &self.endpoint)
            .field("service_name", &self.service_name)
            .field("service_version", &self.service_version)
            .field("environment", &self.environment)
            .field("headers", &redacted_headers)
            .field("max_batch_size", &self.max_batch_size)
            .field("flush_interval", &self.flush_interval)
            .field("timeout", &self.timeout)
            .field("channel_capacity", &self.channel_capacity)
            .finish()
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse_otlp_headers(raw: &str) -> HashMap<String, String> {
    let mut headers = HashMap::new();
    for entry in raw.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        if let Some((raw_k, raw_v)) = entry.split_once('=') {
            let key = percent_decode(raw_k.trim()).trim().to_string();
            let value = percent_decode(raw_v.trim()).trim().to_string();
            if !key.is_empty() {
                headers.insert(key, value);
            }
        }
    }
    headers
}

impl Default for OtlpConfig {
    fn default() -> Self {
        Self {
            endpoint: "http://127.0.0.1:4318/v1/traces".to_string(),
            service_name: "syathir-app".to_string(),
            service_version: env!("CARGO_PKG_VERSION").to_string(),
            environment: "development".to_string(),
            headers: HashMap::new(),
            max_batch_size: 64,
            flush_interval: Duration::from_secs(5),
            timeout: Duration::from_secs(10),
            channel_capacity: 2048,
        }
    }
}

impl OtlpConfig {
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

    pub fn from_env() -> Option<Self> {
        let endpoint = std::env::var("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT")
            .or_else(|_| std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT"))
            .ok()?;
        let service_name = std::env::var("OTEL_SERVICE_NAME")
            .or_else(|_| std::env::var("APP_NAME"))
            .unwrap_or_else(|_| "syathir-app".to_string());
        let env = syathir_core::env_or("APP_ENV", "local");
        let timeout_ms =
            syathir_core::env_parse("OTEL_EXPORTER_OTLP_TIMEOUT", 10_000u64).unwrap_or(10_000);
        let batch_size = syathir_core::env_parse("OTEL_EXPORTER_OTLP_BATCH_SIZE", 64usize)
            .unwrap_or(64)
            .max(1);
        let flush_ms = syathir_core::env_parse("OTEL_EXPORTER_OTLP_FLUSH_INTERVAL_MS", 5_000u64)
            .unwrap_or(5_000)
            .max(100);
        let capacity = syathir_core::env_parse("OTEL_CHANNEL_CAPACITY", 2048usize).unwrap_or(2048);

        let mut cfg = Self::new(endpoint, service_name)
            .with_environment(env)
            .with_timeout(Duration::from_millis(timeout_ms))
            .with_channel_capacity(capacity);
        cfg.max_batch_size = batch_size;
        cfg.flush_interval = Duration::from_millis(flush_ms);
        if let Ok(raw) = std::env::var("OTEL_EXPORTER_OTLP_HEADERS") {
            cfg.headers.extend(parse_otlp_headers(&raw));
        }
        if let Ok(raw) = std::env::var("OTEL_EXPORTER_OTLP_TRACES_HEADERS") {
            cfg.headers.extend(parse_otlp_headers(&raw));
        }
        Some(cfg)
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout.max(Duration::from_millis(100));
        self
    }

    pub fn with_channel_capacity(mut self, capacity: usize) -> Self {
        self.channel_capacity = capacity.max(64);
        self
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

/// `OtlpSpanData` type for otlp.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OtlpSpanData {
    pub trace_id: String,

    pub span_id: String,

    pub parent_span_id: Option<String>,

    pub name: String,

    pub target: String,

    pub start_time_unix_nano: u128,

    pub end_time_unix_nano: u128,

    pub attributes: HashMap<String, String>,

    pub is_error: bool,
}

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

            let status_code = if s.is_error { 2 } else { 1 };
            let mut span_obj = serde_json::Map::new();
            span_obj.insert("traceId".to_string(), json!(s.trace_id));
            span_obj.insert("spanId".to_string(), json!(s.span_id));
            if let Some(parent) = &s.parent_span_id {
                span_obj.insert("parentSpanId".to_string(), json!(parent));
            }
            span_obj.insert("name".to_string(), json!(s.name));
            span_obj.insert("kind".to_string(), json!(2));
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

const MAX_BUFFERED_OTLP_SPANS: usize = 10_000;

/// `OtlpSpanBuffer` type for otlp.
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
            if guard.len() >= MAX_BUFFERED_OTLP_SPANS {
                let overflow = guard.len() + 1 - MAX_BUFFERED_OTLP_SPANS;
                guard.drain(0..overflow);
            }
            guard.push(span);
        }
    }

    pub fn snapshot(&self) -> Vec<OtlpSpanData> {
        self.spans.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn len(&self) -> usize {
        self.spans.lock().map_or(0, |g| g.len())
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
        if field.name() == "trace_id"
            && value.len() == 32
            && value.chars().all(|c| c.is_ascii_hexdigit())
            && !value.bytes().all(|b| b == b'0')
        {
            self.trace_id_override = Some(value.to_ascii_lowercase());
        }
        if field.name() == "error"
            || (field.name() == "otel.status_code" && value.eq_ignore_ascii_case("ERROR"))
        {
            *self.is_error = true;
        }
        self.attributes
            .insert(field.name().to_string(), value.to_string());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        if field.name() == "error" && value {
            *self.is_error = true;
        }
        self.attributes
            .insert(field.name().to_string(), value.to_string());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        if field.name() == "http.status_code" && value >= 500 {
            *self.is_error = true;
        }
        self.attributes
            .insert(field.name().to_string(), value.to_string());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        if field.name() == "http.status_code" && value >= 500 {
            *self.is_error = true;
        }
        self.attributes
            .insert(field.name().to_string(), value.to_string());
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
        .map_or(0, |d| d.as_nanos())
}

fn generate_trace_id_hex() -> String {
    format!("{:032x}", uuid::Uuid::new_v4().as_u128())
}

fn generate_span_id_hex(id: &Id) -> String {
    let seq = SPAN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mixed = id.into_u64().wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ seq;
    format!("{:016x}", mixed.max(1))
}

/// Middleware or guard type `OtlpLayer` for otlp.
#[derive(Clone)]
pub struct OtlpLayer {
    #[cfg(feature = "otlp")]
    sender: Option<tokio::sync::mpsc::Sender<OtlpSpanData>>,
    #[cfg(feature = "otlp")]
    flush_tx: Option<tokio::sync::mpsc::Sender<tokio::sync::oneshot::Sender<usize>>>,
    buffer: Option<OtlpSpanBuffer>,
}

impl OtlpLayer {
    pub fn with_buffer(buffer: OtlpSpanBuffer) -> Self {
        Self {
            #[cfg(feature = "otlp")]
            sender: None,
            #[cfg(feature = "otlp")]
            flush_tx: None,
            buffer: Some(buffer),
        }
    }

    pub async fn flush_now(&self) -> usize {
        #[cfg(feature = "otlp")]
        if let Some(flush_tx) = &self.flush_tx {
            let (tx, rx) = tokio::sync::oneshot::channel();
            if flush_tx.send(tx).await.is_ok() {
                if let Ok(Ok(count)) = tokio::time::timeout(Duration::from_secs(10), rx).await {
                    return count;
                }
            }
        }
        0
    }

    #[cfg(feature = "otlp")]
    pub fn spawn_exporter(config: OtlpConfig) -> (Self, OtlpExporterHandle) {
        let (tx, mut rx) = mpsc::channel::<OtlpSpanData>(config.channel_capacity.max(64));
        let (flush_tx, mut flush_rx) = mpsc::channel::<tokio::sync::oneshot::Sender<usize>>(8);

        let client = reqwest::Client::builder()
            .timeout(config.timeout.max(Duration::from_millis(100)))
            .build()
            .unwrap_or_default();

        tokio::spawn(async move {
            let mut batch = Vec::with_capacity(config.max_batch_size);
            let mut ticker =
                tokio::time::interval(config.flush_interval.max(Duration::from_millis(100)));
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
                        let flushed = batch.len();
                        if !batch.is_empty() {
                            send_otlp_batch(&client, &config, &mut batch).await;
                        }
                        let _ = ack.send(flushed);
                    }
                }
            }
        });

        (
            Self {
                sender: Some(tx),
                flush_tx: Some(flush_tx.clone()),
                buffer: None,
            },
            OtlpExporterHandle { flush_tx },
        )
    }
}

#[cfg(feature = "otlp")]
pub type OtlpFlushHandle = OtlpExporterHandle;

/// `OtlpExporterHandle` type for otlp.
#[cfg(feature = "otlp")]
#[derive(Clone)]
pub struct OtlpExporterHandle {
    flush_tx: mpsc::Sender<tokio::sync::oneshot::Sender<usize>>,
}

#[cfg(feature = "otlp")]
impl OtlpExporterHandle {
    pub async fn flush(&self) {
        let _ = self.flush_now().await;
    }

    pub async fn flush_now(&self) -> usize {
        let (tx, rx) = tokio::sync::oneshot::channel();
        if self.flush_tx.send(tx).await.is_ok() {
            if let Ok(Ok(count)) = tokio::time::timeout(Duration::from_secs(10), rx).await {
                return count;
            }
        }
        0
    }
}

#[cfg(feature = "otlp")]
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

    match req.send().await {
        Ok(resp) if !resp.status().is_success() => {
            tracing::warn!(
                endpoint = %config.endpoint,
                status = %resp.status(),
                "OTLP trace export returned non-success HTTP status"
            );
        }
        Err(e) => {
            tracing::warn!(
                endpoint = %config.endpoint,
                error = %e,
                "OTLP trace export failed"
            );
        }
        Ok(_) => {}
    }
}

impl<S> Layer<S> for OtlpLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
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
        #[cfg(feature = "otlp")]
        if let Some(tx) = &self.sender {
            let _ = tx.try_send(record);
        }
        #[cfg(not(feature = "otlp"))]
        let _ = record;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn test_otlp_layer_captures_parent_child_spans_and_builds_valid_otlp_json() {
        let buffer = OtlpSpanBuffer::new();
        let subscriber =
            tracing_subscriber::registry().with(OtlpLayer::with_buffer(buffer.clone()));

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

        assert_eq!(child_span.trace_id, root_span.trace_id);
        assert_eq!(
            child_span.parent_span_id.as_deref(),
            Some(root_span.span_id.as_str())
        );
        assert_eq!(
            root_span.attributes.get("http.method").map(String::as_str),
            Some("POST")
        );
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

    #[test]
    fn test_parse_otlp_headers() {
        let parsed = parse_otlp_headers("Authorization=Bearer%20tok123, x-tenant = acme%2B1 ,");
        assert_eq!(
            parsed.get("Authorization").map(String::as_str),
            Some("Bearer tok123")
        );
        assert_eq!(parsed.get("x-tenant").map(String::as_str), Some("acme+1"));
        assert_eq!(parsed.len(), 2);
    }
}
