//! Structured tracing subscriber initialization.

use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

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
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            format: LogFormat::Pretty,
            default_filter: "info".to_string(),
        }
    }
}

impl TelemetryConfig {
    /// Production configuration with JSON log formatting.
    pub fn production() -> Self {
        Self {
            format: LogFormat::Json,
            default_filter: "info".to_string(),
        }
    }

    /// Development configuration with pretty colored log formatting.
    pub fn development() -> Self {
        Self {
            format: LogFormat::Pretty,
            default_filter: "debug".to_string(),
        }
    }
}

/// Initialize the global tracing subscriber.
/// Returns true if successfully registered, or false if a subscriber was already set.
pub fn init_subscriber(config: TelemetryConfig) -> bool {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(&config.default_filter));

    match config.format {
        LogFormat::Json => {
            let fmt_layer = tracing_subscriber::fmt::layer()
                .json()
                .flatten_event(true);
            tracing_subscriber::registry()
                .with(filter)
                .with(fmt_layer)
                .try_init()
                .is_ok()
        }
        LogFormat::Compact => {
            let fmt_layer = tracing_subscriber::fmt::layer().compact();
            tracing_subscriber::registry()
                .with(filter)
                .with(fmt_layer)
                .try_init()
                .is_ok()
        }
        LogFormat::Pretty => {
            let fmt_layer = tracing_subscriber::fmt::layer().pretty();
            tracing_subscriber::registry()
                .with(filter)
                .with(fmt_layer)
                .try_init()
                .is_ok()
        }
    }
}
