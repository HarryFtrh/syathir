use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

use crate::telemetry::otlp::{OtlpConfig, OtlpLayer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {

    Pretty,

    Json,

    Compact,
}

#[derive(Debug, Clone)]
pub struct TelemetryConfig {

    pub format: LogFormat,

    pub default_filter: String,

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

    pub fn production() -> Self {
        Self {
            format: LogFormat::Json,
            default_filter: "info".to_string(),
            otlp: OtlpConfig::from_env(),
        }
    }

    pub fn development() -> Self {
        Self {
            format: LogFormat::Pretty,
            default_filter: "debug".to_string(),
            otlp: OtlpConfig::from_env(),
        }
    }

    pub fn with_otlp(mut self, otlp: OtlpConfig) -> Self {
        self.otlp = Some(otlp);
        self
    }
}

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
