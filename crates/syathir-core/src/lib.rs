//! Core types: config, errors, shared state, service container.

#![forbid(unsafe_code)]

pub mod config;
pub mod container;
pub mod error;
pub mod events;
pub mod scope;

pub use config::{
    env_bool, env_or, env_parse, env_required, AppConfig, AuthConfig, Config, DatabaseConfig, Env,
    MailConfig, QueueConfig, ServerConfig, StorageConfig,
};
pub use container::ServiceContainer;
pub use error::{Result, SyathirError};
#[allow(deprecated)]
pub use events::EventBus;
pub use scope::IsolationScopes;

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use tracing_subscriber::EnvFilter;

/// Returns current system epoch time in milliseconds as signed 64-bit integer (SQL BIGINT compatible).
pub fn current_timestamp_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Returns true if APP_ENV is explicitly set to production or prod.
pub fn is_production() -> bool {
    let env = env_or("APP_ENV", "local");
    env.eq_ignore_ascii_case("production") || env.eq_ignore_ascii_case("prod")
}

/// Shared typed application state (config + service registry).
#[derive(Clone, Default)]
pub struct AppState {
    pub config: Arc<Config>,
    pub app_config: Arc<AppConfig>,
    pub services: ServiceContainer,
}

impl AppState {
    pub fn new(config: Config) -> Self {
        let app_config = AppConfig::default();
        Self {
            config: Arc::new(config),
            app_config: Arc::new(app_config),
            services: ServiceContainer::new(),
        }
    }

    pub fn with_app_config(app_config: AppConfig) -> Self {
        let legacy: Config = app_config.clone().into();
        let services = ServiceContainer::new();
        services.set(app_config.clone());
        services.set(app_config.server.clone());
        services.set(app_config.database.clone());
        services.set(app_config.auth.clone());
        services.set(app_config.queue.clone());
        services.set(app_config.storage.clone());
        services.set(app_config.mail.clone());
        Self {
            config: Arc::new(legacy),
            app_config: Arc::new(app_config),
            services,
        }
    }

    pub fn boot_logging(&self) {
        let filter = EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| EnvFilter::new(&self.config.log_level));
        let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
    }
}
