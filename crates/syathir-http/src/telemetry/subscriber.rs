//! Structured tracing subscriber initialization.

use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

use crate::telemetry::otlp::{OtlpConfig, OtlpLayer};

/// Output format for application logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    /// Pretty, human-readable colored log format for local development.
    Pretty,
    /// JSON structured format for production log aggregators (Vector, Loki, ELK, Datadog).
    Json,
    /// Compact text format.
    Compact,
}

/// Configuration options for the telemetry system.
#[derive(Debug, Clone)]
pub struct TelemetryConfig {
    /// Format of log records.
    pub format: LogFormat,
    /// Default log level directives (e.g. "info,syathir=debug").
    pub default_filter: String,
    /// Optional OTLP/HTTP JSON distributed trace exporter configuration.
    pub otlp: Option<OtlpConfig>,
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            format: LogFormat::Pretty,
            default_filter: "info".to_string(),
            otlp: OtlpConfig::from_env(),
        }
    }
}

impl TelemetryConfig {
    /// Production configuration with JSON log formatting.
    pub fn production() -> Self {
        Self {
            format: LogFormat::Json,
            default_filter: "info".to_string(),
            otlp: OtlpConfig::from_env(),
        }
    }

    /// Development configuration with pretty colored log formatting.
    pub fn development() -> Self {
        Self {
            format: LogFormat::Pretty,
            default_filter: "debug".to_string(),
            otlp: OtlpConfig::from_env(),
        }
    }

    /// Enable OpenTelemetry (OTLP/HTTP JSON) span exporting to Jaeger, Tempo, Datadog, or OTel Collector.
    pub fn with_otlp(mut self, otlp: OtlpConfig) -> Self {
        self.otlp = Some(otlp);
        self
    }
}

/// Initialize the global tracing subscriber.
/// Returns true if successfully registered, or false if a subscriber was already set.
pub fn init_subscriber(config: TelemetryConfig) -> bool {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(&config.default_filter));

    let otlp_layer = config.otlp.and_then(|otlp_cfg| {
        if tokio::runtime::Handle::try_current().is_ok() {
            let (layer, _handle) = OtlpLayer::spawn_exporter(otlp_cfg);
            Some(layer)
        } else {
            None
        }
    });

    match config.format {
        LogFormat::Json => {
            let fmt_layer = tracing_subscriber::fmt::layer().json().flatten_event(true);
            tracing_subscriber::registry()
                .with(filter)
                .with(otlp_layer)
                .with(fmt_layer)
                .try_init()
                .is_ok()
        }
        LogFormat::Compact => {
            let fmt_layer = tracing_subscriber::fmt::layer().compact();
            tracing_subscriber::registry()
                .with(filter)
                .with(otlp_layer)
                .with(fmt_layer)
                .try_init()
                .is_ok()
        }
        LogFormat::Pretty => {
            let fmt_layer = tracing_subscriber::fmt::layer().pretty();
            tracing_subscriber::registry()
                .with(filter)
                .with(otlp_layer)
                .with(fmt_layer)
                .try_init()
                .is_ok()
        }
    }
}
