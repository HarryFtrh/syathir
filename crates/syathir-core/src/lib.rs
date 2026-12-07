//! Core types: config, errors, shared state, service container.

#![forbid(unsafe_code)]

/// Current Syathir framework SemVer version string (from `Cargo.toml`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Canonical RFC 9457 Problem Details base URI across all Syathir crates.
pub const PROBLEM_BASE_URI: &str = "https://syathir.dev/problems";

pub mod config;
pub mod container;
pub mod contract;
pub mod error;
pub mod pipeline;
pub mod proxy;
pub mod scope;
pub mod tx;
pub mod uuid_v7;
pub mod w3c;

#[cfg(feature = "i18n")]
pub mod i18n;
#[cfg(feature = "validation")]
pub mod validation;

pub use contract::{Contract, ContractRejection, DomainEvent, ServiceContract};
pub use pipeline::{pipe_fn, Pipe, PipeStack, Pipeline};
pub use proxy::{
    default_trusted_proxies, extract_client_ip, extract_client_ip_from_headers, is_trusted_proxy,
    parse_rfc7239_forwarded, DEFAULT_TRUSTED_PROXIES,
};
pub use tx::{Propagation, TransactionContext, TransactionStatus};
pub use uuid_v7::UuidV7;
pub use w3c::{
    W3cBaggage, W3cTraceContext, HEADER_BAGGAGE, HEADER_REQUEST_ID, HEADER_TRACEPARENT,
    HEADER_TRACESTATE,
};

pub use config::{
    env_bool, env_or, env_parse, env_required, AppConfig, AuthConfig, CacheConfig, Config,
    CorsConfig, DatabaseConfig, Env, I18nConfig, LimiterConfig, MailConfig, QueueConfig,
    SearchConfig, SecurityConfig, ServerConfig, StorageConfig, DEFAULT_APP_NAME,
    DEFAULT_AUTH_COOKIE_PATH, DEFAULT_AUTH_COOKIE_SAME_SITE,
    DEFAULT_AUTH_THROTTLE_LOCKOUT_SECS, DEFAULT_AUTH_THROTTLE_MAX_ATTEMPTS,
    DEFAULT_AUTH_THROTTLE_WINDOW_SECS, DEFAULT_BODY_LIMIT_BYTES, DEFAULT_CACHE_DRIVER,
    DEFAULT_CACHE_PREFIX, DEFAULT_CACHE_TTL_SECS, DEFAULT_CORS_ALLOWED_METHODS,
    DEFAULT_CSRF_COOKIE_NAME, DEFAULT_CSRF_COOKIE_PATH, DEFAULT_CSRF_HEADER_NAME,
    DEFAULT_DATABASE_DIR, DEFAULT_DB_CONNECT_TIMEOUT_SECS, DEFAULT_DB_IDLE_TIMEOUT_SECS,
    DEFAULT_DB_MAX_CONNECTIONS, DEFAULT_DB_MAX_LIFETIME_SECS, DEFAULT_DB_MIN_CONNECTIONS,
    DEFAULT_FALLBACK_LOCALE, DEFAULT_FRAME_OPTIONS, DEFAULT_HOST, DEFAULT_HSTS_MAX_AGE_SECS,
    DEFAULT_IDEMPOTENCY_TTL_SECS, DEFAULT_INERTIA_VERSION, DEFAULT_LOCALE, DEFAULT_LOG_LEVEL,
    DEFAULT_MAIL_DRIVER, DEFAULT_MAIL_FROM_ADDRESS, DEFAULT_MEILISEARCH_HOST,
    DEFAULT_NOTIFICATIONS_TABLE_NAME, DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS,
    DEFAULT_PERMISSIONS_POLICY, DEFAULT_ALT_SVC, DEFAULT_COOP, DEFAULT_CORP, DEFAULT_PORT, DEFAULT_QUEUE_BACKOFF_MS,
    DEFAULT_QUEUE_MAX_RETRIES, DEFAULT_QUEUE_NAME, DEFAULT_QUEUE_PREFIX,
    DEFAULT_QUEUE_TABLE_NAME, DEFAULT_RATE_LIMIT_FALLBACK_KEY, DEFAULT_RATE_LIMIT_MAX,
    DEFAULT_RATE_LIMIT_WINDOW_SECS, DEFAULT_REFERRER_POLICY, DEFAULT_REMEMBER_ME_MAX_AGE_SECS,
    DEFAULT_REQUEST_ID_HEADER, DEFAULT_SEARCH_DRIVER, DEFAULT_SESSION_COOKIE_NAME,
    DEFAULT_SESSION_TTL_SECS, DEFAULT_SIGNED_URL_EXPIRES_PARAM,
    DEFAULT_SIGNED_URL_SIGNATURE_PARAM, DEFAULT_SQLITE_FILENAME, DEFAULT_STORAGE_DIR,
    DEFAULT_STORAGE_DISK, DEFAULT_STORAGE_ROOT, DEFAULT_TOKEN_TTL_SECS,
};
pub use container::ServiceContainer;
pub use error::{Result, SyathirError};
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
        Self::with_app_config(AppConfig::from(config))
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
        services.set(app_config.cache.clone());
        services.set(app_config.limiter.clone());
        services.set(app_config.i18n.clone());
        services.set(app_config.cors.clone());
        services.set(app_config.search.clone());
        services.set(app_config.security.clone());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_app_state_new_syncs_app_config_and_services() {
        let cfg = Config {
            app_name: "CustomApp".to_string(),
            port: 9090,
            ..Default::default()
        };
        let state = AppState::new(cfg);
        assert_eq!(state.config.app_name, "CustomApp");
        assert_eq!(state.app_config.server.name, "CustomApp");
        assert_eq!(state.app_config.server.port, 9090);
        let server_cfg = state.services.get::<ServerConfig>().expect("ServerConfig in services");
        assert_eq!(server_cfg.name, "CustomApp");
        assert_eq!(server_cfg.port, 9090);
    }
}
