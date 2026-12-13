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

    pub fn from_env() -> Self {
        let is_prod = syathir_core::is_production();
        let format_str = syathir_core::env_or("LOG_FORMAT", if is_prod { "json" } else { "pretty" });
        let format = match format_str.trim().to_ascii_lowercase().as_str() {
            "json" => LogFormat::Json,
            "compact" => LogFormat::Compact,
            _ => LogFormat::Pretty,
        };
        let default_filter = syathir_core::env_or("LOG_LEVEL", syathir_core::DEFAULT_LOG_LEVEL);
        Self {
            format,
            default_filter,
            otlp: OtlpConfig::from_env(),
        }
    }

    pub fn from_app_config(cfg: &syathir_core::AppConfig) -> Self {
        let format_str = syathir_core::env_or(
            "LOG_FORMAT",
            if cfg.server.env.is_production() { "json" } else { "pretty" },
        );
        let format = match format_str.trim().to_ascii_lowercase().as_str() {
            "json" => LogFormat::Json,
            "compact" => LogFormat::Compact,
            _ => LogFormat::Pretty,
        };
        Self {
            format,
            default_filter: cfg.server.log_level.clone(),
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

    #[cfg(feature = "otlp")]
    let otlp_layer = config.otlp.and_then(|otlp_cfg| {
        if tokio::runtime::Handle::try_current().is_ok() {
            let (layer, _handle) = OtlpLayer::spawn_exporter(otlp_cfg);
            Some(layer)
        } else {
            None
        }
    });
    #[cfg(not(feature = "otlp"))]
    let otlp_layer: Option<OtlpLayer> = {
        if config.otlp.is_some() {
            tracing::debug!("OTLP config detected, but `otlp` Cargo feature is not enabled; skipping HTTP exporter");
        }
        None
    };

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
