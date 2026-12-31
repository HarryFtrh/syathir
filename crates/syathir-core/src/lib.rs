#![forbid(unsafe_code)]

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub const PROBLEM_BASE_URI: &str = config::DEFAULT_PROBLEM_BASE_URI;

pub fn problem_base_uri() -> String {
    env_or("PROBLEM_BASE_URI", PROBLEM_BASE_URI)
        .trim_end_matches('/')
        .to_string()
}

pub fn problem_type_uri(slug: &str) -> String {
    let base = problem_base_uri();
    let clean_slug = slug.trim_start_matches('/');
    format!("{base}/{clean_slug}")
}

pub mod config;
pub mod config_loader;
pub mod container;
pub mod contract;
pub mod correlation;
pub mod crypto;
pub mod error;
pub mod proxy;
pub mod scope;
pub mod upload;
pub mod uuid_v7;
pub mod w3c;

pub use config_loader::{load_layered_config_files, parse_layered_toml};
pub use contract::DomainEvent;
pub use correlation::{
    current_request_correlation, notify_sql_observers, record_request_sql_trace,
    register_sql_observer, scope_request_correlation, set_correlation_tenant_scope,
    set_correlation_user, take_request_sql_trace, RequestCorrelation, SqlObservation, SqlObserver,
};
pub use proxy::{
    default_trusted_proxies, extract_client_ip_from_headers, extract_client_ip_with_cf,
    extract_client_ip_with_cf_proxies, is_trusted_proxy, parse_rfc7239_forwarded,
    DEFAULT_TRUSTED_PROXIES,
};
pub use uuid_v7::UuidV7;
pub use w3c::{
    current_trace_context, current_trace_headers, with_trace_context, ActiveTrace, W3cBaggage,
    W3cTraceContext, HEADER_BAGGAGE, HEADER_REQUEST_ID, HEADER_TRACEPARENT, HEADER_TRACESTATE,
};

pub use config::{
    env_bool, env_or, env_parse, env_required, resolve_app_secret, resolve_app_secret_with,
    AppConfig, AuthConfig, CacheConfig, CorsConfig, DatabaseConfig, Env, I18nConfig, LimiterConfig,
    MailConfig, NotificationsConfig, QueueConfig, SearchConfig, SecurityConfig, ServerConfig,
    StorageConfig, DEFAULT_ALT_SVC, DEFAULT_APP_NAME, DEFAULT_AUTH_COOKIE_PATH,
    DEFAULT_AUTH_COOKIE_SAME_SITE, DEFAULT_AUTH_THROTTLE_LOCKOUT_SECS,
    DEFAULT_AUTH_THROTTLE_MAX_ATTEMPTS, DEFAULT_AUTH_THROTTLE_WINDOW_SECS,
    DEFAULT_BODY_LIMIT_BYTES, DEFAULT_CACHE_DRIVER, DEFAULT_CACHE_PREFIX, DEFAULT_CACHE_TTL_SECS,
    DEFAULT_COOP, DEFAULT_CORP, DEFAULT_CORS_ALLOWED_METHODS, DEFAULT_CSRF_COOKIE_NAME,
    DEFAULT_CSRF_COOKIE_PATH, DEFAULT_CSRF_HEADER_NAME, DEFAULT_DATABASE_DIR,
    DEFAULT_DB_CONNECT_TIMEOUT_SECS, DEFAULT_DB_IDLE_TIMEOUT_SECS, DEFAULT_DB_MAX_CONNECTIONS,
    DEFAULT_DB_MAX_LIFETIME_SECS, DEFAULT_DB_MIN_CONNECTIONS, DEFAULT_ELASTICSEARCH_URL,
    DEFAULT_FALLBACK_LOCALE, DEFAULT_FRAME_OPTIONS, DEFAULT_HOST, DEFAULT_HSTS_MAX_AGE_SECS,
    DEFAULT_IDEMPOTENCY_TTL_SECS, DEFAULT_INERTIA_VERSION, DEFAULT_LOCALE, DEFAULT_LOG_LEVEL,
    DEFAULT_MAIL_DRIVER, DEFAULT_MAIL_FROM_ADDRESS, DEFAULT_MEILISEARCH_HOST,
    DEFAULT_NOTIFICATIONS_TABLE_NAME, DEFAULT_OPENSEARCH_URL,
    DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS, DEFAULT_PERMISSIONS_POLICY, DEFAULT_PORT,
    DEFAULT_QUEUE_BACKOFF_MS, DEFAULT_QUEUE_MAX_RETRIES, DEFAULT_QUEUE_NAME, DEFAULT_QUEUE_PREFIX,
    DEFAULT_QUEUE_TABLE_NAME, DEFAULT_RATE_LIMIT_FALLBACK_KEY, DEFAULT_RATE_LIMIT_MAX,
    DEFAULT_RATE_LIMIT_WINDOW_SECS, DEFAULT_REFERRER_POLICY, DEFAULT_REMEMBER_ME_MAX_AGE_SECS,
    DEFAULT_REQUEST_ID_HEADER, DEFAULT_SEARCH_DRIVER, DEFAULT_SESSION_COOKIE_NAME,
    DEFAULT_SESSION_TTL_SECS, DEFAULT_SIGNED_URL_EXPIRES_PARAM, DEFAULT_SIGNED_URL_SIGNATURE_PARAM,
    DEFAULT_SQLITE_FILENAME, DEFAULT_STORAGE_DIR, DEFAULT_STORAGE_DISK, DEFAULT_STORAGE_ROOT,
    DEFAULT_TOKEN_TTL_SECS,
};
pub use container::ServiceContainer;
pub use crypto::{
    decode_key_material, derive_domain_key, derive_domain_key_hex, hkdf_sha256_expand,
    hkdf_sha256_extract, resolve_domain_secret_hex, DomainKeyRing, KeyDomain,
};
pub use error::{Result, SyathirError};
pub use scope::{AuthEvaluated, IsolationScopes, VerifiedIdentity};

/// Escape HTML special characters (`&`, `<`, `>`, `"`, `'`) to prevent XSS in server-rendered HTML.
pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub fn current_timestamp_ms() -> i64 {
    now_ms() as i64
}

pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

pub fn is_production() -> bool {
    Env::from_env().is_production()
}

pub fn is_production_like() -> bool {
    Env::from_env().is_production_like()
}

/// Tracks background tasks spawned on [`AppState`] and coordinates graceful cancellation
/// and draining on server shutdown (`SIGTERM` / `SIGINT`).
#[derive(Clone, Default)]
pub struct BackgroundTasks {
    tracker: tokio_util::task::TaskTracker,
    cancel: tokio_util::sync::CancellationToken,
}

impl BackgroundTasks {
    pub fn new() -> Self {
        Self::default()
    }

    /// Spawn a background future tracked for graceful shutdown draining.
    pub fn spawn<F>(&self, fut: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.tracker.spawn(fut)
    }

    /// Returns a child cancellation token that cancels when server shutdown begins.
    pub fn token(&self) -> tokio_util::sync::CancellationToken {
        self.cancel.child_token()
    }

    pub fn len(&self) -> usize {
        self.tracker.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracker.is_empty()
    }

    /// Signals cancellation to all tracked tasks, closes the tracker, and waits up to `timeout`
    /// for all in-flight background tasks to finish. Returns `true` if all tasks drained cleanly.
    pub async fn cancel_and_drain(&self, timeout: std::time::Duration) -> bool {
        self.cancel.cancel();
        self.tracker.close();
        if self.tracker.is_empty() {
            return true;
        }
        tokio::time::timeout(timeout, self.tracker.wait())
            .await
            .is_ok()
    }
}

/// `AppState` type for src.
#[derive(Clone, Default)]
pub struct AppState {
    pub app_config: Arc<AppConfig>,
    pub services: ServiceContainer,
    pub tasks: BackgroundTasks,
}

impl AppState {
    pub fn new(app_config: AppConfig) -> Self {
        Self::with_app_config(app_config)
    }

    pub fn with_app_config(app_config: AppConfig) -> Self {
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
        services.set(app_config.notifications.clone());
        Self {
            app_config: Arc::new(app_config),
            services,
            tasks: BackgroundTasks::new(),
        }
    }

    /// Spawn a background task tracked by [`AppState::tasks`] for automatic graceful drain.
    pub fn spawn_background<F>(&self, fut: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.tasks.spawn(fut)
    }

    /// Returns a child cancellation token that fires when the server begins shutting down.
    pub fn shutdown_token(&self) -> tokio_util::sync::CancellationToken {
        self.tasks.token()
    }
}

/// Platform `O_NOFOLLOW` open flag for symlink-safe file access on Unix.
#[cfg(all(
    target_os = "linux",
    any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    )
))]
pub const O_NOFOLLOW: i32 = 0o100000;
/// Platform `O_NOFOLLOW` open flag for symlink-safe file access on Unix.
#[cfg(all(target_os = "linux", any(target_arch = "mips", target_arch = "mips64")))]
pub const O_NOFOLLOW: i32 = 0x20000;
/// Platform `O_NOFOLLOW` open flag for symlink-safe file access on Unix.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "sparc", target_arch = "sparc64")
))]
pub const O_NOFOLLOW: i32 = 0x20000;
/// Platform `O_NOFOLLOW` open flag for symlink-safe file access on Unix.
#[cfg(all(
    target_os = "linux",
    not(any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "powerpc",
        target_arch = "powerpc64",
        target_arch = "mips",
        target_arch = "mips64",
        target_arch = "sparc",
        target_arch = "sparc64"
    ))
))]
pub const O_NOFOLLOW: i32 = 0o400000;
/// Platform `O_NOFOLLOW` open flag for symlink-safe file access on Unix.
#[cfg(any(
    target_os = "macos",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
pub const O_NOFOLLOW: i32 = 0x0100;

/// Open a regular file for reading while refusing to follow a final-component symlink
/// (`O_NOFOLLOW` on Unix, symlink metadata guard on Windows), closing `symlink_metadata` → `open` TOCTOU races.
pub fn open_file_nofollow(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    #[cfg(windows)]
    {
        if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Refusing to follow symbolic link",
            ));
        }
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(O_NOFOLLOW);
    }
    let file = opts.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Path is not a regular file",
        ));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_app_state_new_syncs_app_config_and_services() {
        let mut cfg = AppConfig::default();
        cfg.server.name = "CustomApp".to_string();
        cfg.server.port = 9090;
        let state = AppState::with_app_config(cfg);
        assert_eq!(state.app_config.server.name, "CustomApp");
        assert_eq!(state.app_config.server.port, 9090);
        let server_cfg = state
            .services
            .get::<ServerConfig>()
            .expect("ServerConfig in services");
        assert_eq!(server_cfg.name, "CustomApp");
        assert_eq!(server_cfg.port, 9090);
    }
}
