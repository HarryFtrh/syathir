//! Core types: config, errors, shared state, service container.

#![forbid(unsafe_code)]

pub mod config;
pub mod container;
pub mod error;
pub mod events;

pub use config::{
    env_bool, env_or, env_parse, env_required, AppConfig, AuthConfig, Config, DatabaseConfig, Env,
    MailConfig, QueueConfig, ServerConfig, StorageConfig,
};
pub use container::ServiceContainer;
pub use error::{Result, SyathirError};
pub use events::EventBus;

/// Core tenant identifier for multi-tenant PBF / Fail-Closed RLS scoping.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub struct TenantId(pub i64);

impl TenantId {
    pub fn get(self) -> i64 {
        self.0
    }
}

impl std::fmt::Display for TenantId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Core location / branch identifier for multi-branch applications.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub struct LocationId(pub i64);

impl LocationId {
    pub fn get(self) -> i64 {
        self.0
    }
}

impl std::fmt::Display for LocationId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

use std::sync::Arc;

use tracing_subscriber::EnvFilter;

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
