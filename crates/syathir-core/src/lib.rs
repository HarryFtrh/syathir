//! Core types: config, errors, shared state, service container.

#![forbid(unsafe_code)]

pub mod config;
pub mod container;
pub mod error;
pub mod events;

pub use config::{Config, Env};
pub use container::ServiceContainer;
pub use error::{Result, SyathirError};
pub use events::EventBus;

use std::sync::Arc;

use tracing_subscriber::EnvFilter;

/// Shared typed application state (config + service registry).
#[derive(Clone, Default)]
pub struct AppState {
    pub config: Arc<Config>,
    pub services: ServiceContainer,
}

impl AppState {
    pub fn new(config: Config) -> Self {
        Self {
            config: Arc::new(config),
            services: ServiceContainer::new(),
        }
    }

    pub fn boot_logging(&self) {
        let filter = EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| EnvFilter::new(&self.config.log_level));
        let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
    }
}
