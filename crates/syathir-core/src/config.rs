//! Environment and application configuration (`.env` + typed config).

use std::env;
use std::net::SocketAddr;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Result, SyathirError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Env {
    #[default]
    Local,
    Development,
    Staging,
    Production,
    Testing,
}

impl Env {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "production" | "prod" => Self::Production,
            "staging" | "stage" => Self::Staging,
            "testing" | "test" => Self::Testing,
            "development" | "dev" => Self::Development,
            _ => Self::Local,
        }
    }

    pub fn is_production(self) -> bool {
        matches!(self, Self::Production)
    }
}

/// Default server loopback host address.
pub const DEFAULT_HOST: &str = "127.0.0.1";
/// Default application HTTP port.
pub const DEFAULT_PORT: u16 = 8000;
/// Default application name.
pub const DEFAULT_APP_NAME: &str = "Syathir";
/// Default logging directives.
pub const DEFAULT_LOG_LEVEL: &str = "info,syathir=debug";
/// Default authentication token lifetime: 30 days in seconds.
pub const DEFAULT_TOKEN_TTL_SECS: u64 = 30 * 86_400;
/// Default session lifetime: 24 hours in seconds.
pub const DEFAULT_SESSION_TTL_SECS: u64 = 86_400;
/// Default maximum database connection pool size.
pub const DEFAULT_DB_MAX_CONNECTIONS: u32 = 10;
/// Default minimum database connection pool size.
pub const DEFAULT_DB_MIN_CONNECTIONS: u32 = 1;
/// Default database connect timeout in seconds.
pub const DEFAULT_DB_CONNECT_TIMEOUT_SECS: u64 = 8;
/// Default database idle connection timeout in seconds.
pub const DEFAULT_DB_IDLE_TIMEOUT_SECS: u64 = 300;
/// Default database connection max lifetime in seconds.
pub const DEFAULT_DB_MAX_LIFETIME_SECS: u64 = 1800;
/// Default queue max retry attempts.
pub const DEFAULT_QUEUE_MAX_RETRIES: u32 = 3;
/// Default queue backoff in milliseconds.
pub const DEFAULT_QUEUE_BACKOFF_MS: u64 = 100;
/// Default sender email address. MUST be overridden via `MAIL_FROM_ADDRESS` in production.
/// Using `.localhost` domain is intentional — it will be rejected by real SMTP servers, forcing
/// framework users to configure a valid address before deployment.
pub const DEFAULT_MAIL_FROM_ADDRESS: &str = "no-reply@example.localhost";

/// Default request body payload limit: 10 megabytes in bytes.
pub const DEFAULT_BODY_LIMIT_BYTES: usize = 10 * 1024 * 1024;
/// Default HTTP Strict Transport Security (HSTS) max age: 1 year in seconds.
pub const DEFAULT_HSTS_MAX_AGE_SECS: u64 = 31_536_000;
/// Default Permissions-Policy directive.
pub const DEFAULT_PERMISSIONS_POLICY: &str = "geolocation=(), camera=(), microphone=()";
/// Default Cross-Origin-Opener-Policy directive.
pub const DEFAULT_COOP: &str = "same-origin";
/// Default Cross-Origin-Resource-Policy directive.
pub const DEFAULT_CORP: &str = "same-origin";
/// Default HTTP/3 Alt-Svc directive.
pub const DEFAULT_ALT_SVC: &str = "h3=\":443\"; ma=86400";
/// Default Referrer-Policy directive.
pub const DEFAULT_REFERRER_POLICY: &str = "strict-origin-when-cross-origin";
/// Default X-Frame-Options directive.
pub const DEFAULT_FRAME_OPTIONS: &str = "SAMEORIGIN";
/// Default 30-day remember-me max age in seconds.
pub const DEFAULT_REMEMBER_ME_MAX_AGE_SECS: u64 = 30 * 86_400;

/// 1-hour password reset token TTL in seconds.
pub const DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS: u64 = 3_600;
/// Default TTL for idempotency records (24 hours in seconds).
pub const DEFAULT_IDEMPOTENCY_TTL_SECS: u64 = 86_400;
/// Default rate limit maximum requests per window.
pub const DEFAULT_RATE_LIMIT_MAX: u32 = 60;
/// Default rate limit sliding window in seconds.
pub const DEFAULT_RATE_LIMIT_WINDOW_SECS: u64 = 60;
/// Default fallback identifier when client IP or proxy header is unavailable.
pub const DEFAULT_RATE_LIMIT_FALLBACK_KEY: &str = "unknown_client";
/// Default cookie name storing CSRF token.
pub const DEFAULT_CSRF_COOKIE_NAME: &str = "_syathir_csrf";
/// Default header name where client must pass the CSRF token.
pub const DEFAULT_CSRF_HEADER_NAME: &str = "x-csrf-token";
/// Default cookie path for CSRF protection.
pub const DEFAULT_CSRF_COOKIE_PATH: &str = "/";
/// Default storage disk name.
pub const DEFAULT_STORAGE_DISK: &str = "local";
/// Default storage root path for application assets.
pub const DEFAULT_STORAGE_ROOT: &str = "storage/app";
/// Default storage top-level directory.
pub const DEFAULT_STORAGE_DIR: &str = "storage";
/// Default session cookie name.
pub const DEFAULT_SESSION_COOKIE_NAME: &str = "_syathir_session";
/// Default background queue driver (`"memory"`, `"redis"`, or `"database"`).
pub const DEFAULT_QUEUE_DRIVER: &str = "memory";
/// Default background queue name.
pub const DEFAULT_QUEUE_NAME: &str = "default";
/// Default queue key prefix in Redis/distributed stores.
pub const DEFAULT_QUEUE_PREFIX: &str = "syathir_queue";
/// Default database queue table name.
pub const DEFAULT_QUEUE_TABLE_NAME: &str = "_syathir_jobs";
/// Default correlation request ID header name.
pub const DEFAULT_REQUEST_ID_HEADER: &str = "x-request-id";
/// Default cache storage driver name.
pub const DEFAULT_CACHE_DRIVER: &str = "memory";
/// Default cache key prefix.
pub const DEFAULT_CACHE_PREFIX: &str = "syathir_cache";
/// Default cache entry TTL in seconds.
pub const DEFAULT_CACHE_TTL_SECS: u64 = 3_600;
/// Default query parameter name for signed URL expiration.
pub const DEFAULT_SIGNED_URL_EXPIRES_PARAM: &str = "expires";
/// Default query parameter name for signed URL HMAC signature.
pub const DEFAULT_SIGNED_URL_SIGNATURE_PARAM: &str = "signature";
/// Default SQLite database filename.
pub const DEFAULT_SQLITE_FILENAME: &str = "syathir.sqlite";
/// Default database migrations / SQLite directory.
pub const DEFAULT_DATABASE_DIR: &str = "database";
/// Default outgoing mail driver.
pub const DEFAULT_MAIL_DRIVER: &str = "log";
/// Default application locale.
pub const DEFAULT_LOCALE: &str = "en";
/// Default application fallback locale.
pub const DEFAULT_FALLBACK_LOCALE: &str = "en";
/// Default Inertia asset version.
pub const DEFAULT_INERTIA_VERSION: &str = "1.0.0";
/// Default auth throttle max failed attempts before lockout.
pub const DEFAULT_AUTH_THROTTLE_MAX_ATTEMPTS: u32 = 5;
/// Default auth throttle observation window in seconds.
pub const DEFAULT_AUTH_THROTTLE_WINDOW_SECS: u64 = 60;
/// Default auth throttle lockout duration in seconds.
pub const DEFAULT_AUTH_THROTTLE_LOCKOUT_SECS: u64 = 900;
/// Default database notification table name.
pub const DEFAULT_NOTIFICATIONS_TABLE_NAME: &str = "_syathir_notifications";
/// Default Search full-text search driver.
pub const DEFAULT_SEARCH_DRIVER: &str = "memory";
/// Default Meilisearch HTTP host.
pub const DEFAULT_MEILISEARCH_HOST: &str = "http://localhost:7700";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub app_name: String,
    pub env: Env,
    pub debug: bool,
    pub host: String,
    pub port: u16,
    pub log_level: String,
    pub database_url: Option<String>,
    pub trusted_proxies: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            app_name: env_or("APP_NAME", DEFAULT_APP_NAME),
            env: Env::Local,
            debug: true,
            host: env_or("APP_HOST", DEFAULT_HOST),
            port: env_parse("APP_PORT", DEFAULT_PORT).unwrap_or(DEFAULT_PORT),
            log_level: env_or("LOG_LEVEL", DEFAULT_LOG_LEVEL),
            database_url: env::var("DATABASE_URL")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            trusted_proxies: parse_trusted_proxies_from_env(),
        }
    }
}

pub fn parse_trusted_proxies_from_env() -> Vec<String> {
    if let Ok(raw) = env::var("TRUSTED_PROXIES").or_else(|_| env::var("APP_TRUSTED_PROXIES")) {
        let list: Vec<String> = raw
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !list.is_empty() {
            return list;
        }
    }
    crate::proxy::default_trusted_proxies()
}

impl Config {
    /// Load `.env` (if present) then build config from environment variables.
    pub fn from_env() -> Result<Self> {
        let _ = dotenvy::dotenv();
        Self::from_process_env()
    }

    pub fn from_env_file(path: impl AsRef<Path>) -> Result<Self> {
        dotenvy::from_path(path.as_ref()).map_err(|e| SyathirError::Config(e.to_string()))?;
        Self::from_process_env()
    }

    fn from_process_env() -> Result<Self> {
        let app_name = env_or("APP_NAME", DEFAULT_APP_NAME);
        let env_type = env::var("APP_ENV")
            .map(|v| Env::parse(&v))
            .unwrap_or(Env::Local);
        let raw_debug = env::var("APP_DEBUG")
            .map(|v| parse_bool(&v))
            .unwrap_or(true);
        let debug = if env_type.is_production() {
            false
        } else {
            raw_debug
        };
        let host = env_or("APP_HOST", DEFAULT_HOST);
        let port = match env::var("APP_PORT") {
            Ok(v) => v
                .parse()
                .map_err(|_| SyathirError::Config(format!("invalid APP_PORT: {v}")))?,
            Err(_) => DEFAULT_PORT,
        };
        let log_level = env_or("LOG_LEVEL", DEFAULT_LOG_LEVEL);
        let database_url = env::var("DATABASE_URL")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let trusted_proxies = parse_trusted_proxies_from_env();

        Ok(Config {
            app_name,
            env: env_type,
            debug,
            host,
            port,
            log_level,
            database_url,
            trusted_proxies,
        })
    }

    /// Try to parse host and port into a `SocketAddr`, failing fast if `host` is invalid.
    pub fn try_listen_addr(&self) -> Result<SocketAddr> {
        let ip: std::net::IpAddr = self
            .host
            .parse()
            .map_err(|e| SyathirError::Config(format!("Invalid APP_HOST `{}`: {e}", self.host)))?;
        Ok(SocketAddr::from((ip, self.port)))
    }

    /// Returns the parsed `SocketAddr`, falling back to 127.0.0.1 if invalid.
    /// Prefer `try_listen_addr()` in server startup contexts to fail fast on invalid host configuration.
    pub fn listen_addr(&self) -> SocketAddr {
        self.try_listen_addr()
            .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], self.port)))
    }
}

fn parse_bool(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Read environment variable or return default string.
pub fn env_or(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_string())
}

/// Read and parse environment variable or return default value.
/// Returns error if key is present but cannot be parsed (Fail-Fast).
pub fn env_parse<T>(key: &str, default: T) -> Result<T>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    match env::var(key) {
        Ok(v) => v.parse::<T>().map_err(|e| {
            SyathirError::Config(format!("Invalid environment variable `{key}={v}`: {e}"))
        }),
        Err(_) => Ok(default),
    }
}

/// Read required environment variable.
/// Returns descriptive error if missing or empty (Fail-Fast).
pub fn env_required(key: &str) -> Result<String> {
    match env::var(key) {
        Ok(v) if !v.trim().is_empty() => Ok(v),
        _ => Err(SyathirError::Config(format!(
            "Missing required environment variable `{key}`"
        ))),
    }
}

/// Parse boolean environment variable ("1", "true", "yes", "on").
pub fn env_bool(key: &str, default: bool) -> bool {
    match env::var(key) {
        Ok(v) => parse_bool(&v),
        Err(_) => default,
    }
}

/// Server and application runtime configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    pub name: String,
    pub env: Env,
    pub debug: bool,
    pub host: String,
    pub port: u16,
    pub log_level: String,
    pub trusted_proxies: Vec<String>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            name: env_or("APP_NAME", DEFAULT_APP_NAME),
            env: Env::Local,
            debug: true,
            host: env_or("APP_HOST", DEFAULT_HOST),
            port: env_parse("APP_PORT", DEFAULT_PORT).unwrap_or(DEFAULT_PORT),
            log_level: env_or("LOG_LEVEL", DEFAULT_LOG_LEVEL),
            trusted_proxies: parse_trusted_proxies_from_env(),
        }
    }
}

/// Database connection pool and driver configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatabaseConfig {
    pub url: Option<String>,
    pub read_replica_url: Option<String>,
    pub max_connections: u32,
    pub min_connections: u32,
    pub connect_timeout_secs: u64,
    pub sqlx_logging: bool,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            url: env::var("DATABASE_URL")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            read_replica_url: env::var("DATABASE_READ_URL")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            max_connections: env_parse("DB_MAX_CONNECTIONS", DEFAULT_DB_MAX_CONNECTIONS)
                .unwrap_or(DEFAULT_DB_MAX_CONNECTIONS),
            min_connections: env_parse("DB_MIN_CONNECTIONS", DEFAULT_DB_MIN_CONNECTIONS)
                .unwrap_or(DEFAULT_DB_MIN_CONNECTIONS),
            connect_timeout_secs: env_parse("DB_CONNECT_TIMEOUT", DEFAULT_DB_CONNECT_TIMEOUT_SECS)
                .unwrap_or(DEFAULT_DB_CONNECT_TIMEOUT_SECS),
            sqlx_logging: env_bool("DB_LOGGING", false),
        }
    }
}

pub const DEFAULT_AUTH_COOKIE_PATH: &str = "/";
pub const DEFAULT_AUTH_COOKIE_SAME_SITE: &str = "Lax";

/// Authentication and token session configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthConfig {
    pub token_ttl_secs: Option<u64>,
    pub session_max_age_secs: u64,
    pub remember_me_max_age_secs: u64,
    pub reset_token_ttl_secs: u64,
    pub cookie_name: String,
    pub cookie_path: String,
    pub cookie_same_site: String,
    pub cookie_domain: Option<String>,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            token_ttl_secs: Some(
                env_parse("AUTH_TOKEN_TTL_SECS", DEFAULT_TOKEN_TTL_SECS)
                    .unwrap_or(DEFAULT_TOKEN_TTL_SECS),
            ),
            session_max_age_secs: env_parse("AUTH_SESSION_MAX_AGE_SECS", DEFAULT_SESSION_TTL_SECS)
                .unwrap_or(DEFAULT_SESSION_TTL_SECS),
            remember_me_max_age_secs: env_parse("AUTH_REMEMBER_ME_MAX_AGE_SECS", DEFAULT_REMEMBER_ME_MAX_AGE_SECS)
                .unwrap_or(DEFAULT_REMEMBER_ME_MAX_AGE_SECS),
            reset_token_ttl_secs: env_parse("AUTH_RESET_TOKEN_TTL_SECS", DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS)
                .unwrap_or(DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS),
            cookie_name: env_or("AUTH_COOKIE_NAME", DEFAULT_SESSION_COOKIE_NAME),
            cookie_path: env_or("AUTH_COOKIE_PATH", DEFAULT_AUTH_COOKIE_PATH),
            cookie_same_site: env_or("AUTH_COOKIE_SAME_SITE", DEFAULT_AUTH_COOKIE_SAME_SITE),
            cookie_domain: env::var("AUTH_COOKIE_DOMAIN").ok().filter(|d| !d.trim().is_empty()),
        }
    }
}

/// Background queue worker configuration.
/// Background job queue configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueConfig {
    /// Queue backend driver (`"memory"`, `"redis"`, or `"database"`).
    pub driver: String,
    /// Logical queue channel name (e.g. `"default"`, `"high"`, `"emails"`).
    pub default_queue: String,
    pub max_retries: u32,
    pub base_backoff_ms: u64,
}

fn resolve_queue_driver_from_env() -> String {
    if let Ok(val) = env::var("QUEUE_DRIVER").or_else(|_| env::var("QUEUE_CONNECTION")) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    DEFAULT_QUEUE_DRIVER.to_string()
}

fn resolve_queue_name_from_env() -> String {
    if let Ok(val) = env::var("QUEUE_NAME").or_else(|_| env::var("QUEUE_DEFAULT")) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    DEFAULT_QUEUE_NAME.to_string()
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            driver: resolve_queue_driver_from_env(),
            default_queue: resolve_queue_name_from_env(),
            max_retries: env_parse("QUEUE_MAX_RETRIES", DEFAULT_QUEUE_MAX_RETRIES)
                .unwrap_or(DEFAULT_QUEUE_MAX_RETRIES),
            base_backoff_ms: env_parse("QUEUE_BACKOFF_MS", DEFAULT_QUEUE_BACKOFF_MS)
                .unwrap_or(DEFAULT_QUEUE_BACKOFF_MS),
        }
    }
}

/// File storage and disks configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageConfig {
    pub default_disk: String,
    pub local_root: String,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            default_disk: env_or("STORAGE_DISK", DEFAULT_STORAGE_DISK),
            local_root: env_or("STORAGE_ROOT", DEFAULT_STORAGE_ROOT),
        }
    }
}

/// Outgoing mail configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MailConfig {
    pub driver: String,
    pub from_address: String,
    pub from_name: String,
}

impl Default for MailConfig {
    fn default() -> Self {
        Self {
            driver: env_or("MAIL_DRIVER", DEFAULT_MAIL_DRIVER),
            from_address: env_or("MAIL_FROM_ADDRESS", DEFAULT_MAIL_FROM_ADDRESS),
            from_name: env_or("MAIL_FROM_NAME", DEFAULT_APP_NAME),
        }
    }
}

/// Cache driver and prefix configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheConfig {
    pub driver: String,
    pub redis_url: Option<String>,
    pub prefix: String,
    pub default_ttl_secs: u64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            driver: env_or("CACHE_DRIVER", DEFAULT_CACHE_DRIVER),
            redis_url: env::var("REDIS_URL").ok().filter(|s| !s.trim().is_empty()),
            prefix: env_or("CACHE_PREFIX", DEFAULT_CACHE_PREFIX),
            default_ttl_secs: env_parse("CACHE_TTL_SECS", DEFAULT_CACHE_TTL_SECS)
                .unwrap_or(DEFAULT_CACHE_TTL_SECS),
        }
    }
}

/// Rate limiting policies configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LimiterConfig {
    pub max: u32,
    pub window_secs: u64,
}

fn resolve_limiter_max_from_env() -> Result<u32> {
    if env::var("LIMITER_MAX").is_ok() {
        env_parse("LIMITER_MAX", DEFAULT_RATE_LIMIT_MAX)
    } else {
        env_parse("RATE_LIMIT_MAX", DEFAULT_RATE_LIMIT_MAX)
    }
}

fn resolve_limiter_window_from_env() -> Result<u64> {
    if env::var("LIMITER_WINDOW_SECS").is_ok() {
        env_parse("LIMITER_WINDOW_SECS", DEFAULT_RATE_LIMIT_WINDOW_SECS)
    } else {
        env_parse("RATE_LIMIT_WINDOW_SECS", DEFAULT_RATE_LIMIT_WINDOW_SECS)
    }
}

impl Default for LimiterConfig {
    fn default() -> Self {
        Self {
            max: resolve_limiter_max_from_env().unwrap_or(DEFAULT_RATE_LIMIT_MAX),
            window_secs: resolve_limiter_window_from_env()
                .unwrap_or(DEFAULT_RATE_LIMIT_WINDOW_SECS),
        }
    }
}

/// Internationalization and locale configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct I18nConfig {
    pub default_locale: String,
    pub fallback_locale: String,
}

impl Default for I18nConfig {
    fn default() -> Self {
        Self {
            default_locale: env_or("APP_LOCALE", DEFAULT_LOCALE),
            fallback_locale: env_or("APP_FALLBACK_LOCALE", DEFAULT_FALLBACK_LOCALE),
        }
    }
}

pub const DEFAULT_CORS_ALLOWED_METHODS: &str = "GET,POST,PUT,PATCH,DELETE,HEAD,OPTIONS";

/// Cross-Origin Resource Sharing (CORS) configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorsConfig {
    pub allowed_origins: Vec<String>,
    pub allowed_methods: Vec<String>,
    pub allowed_headers: Vec<String>,
    pub allow_credentials: bool,
}

impl Default for CorsConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

impl CorsConfig {
    pub fn from_env() -> Self {
        let origins = env::var("CORS_ALLOWED_ORIGINS")
            .ok()
            .map(|s| {
                s.split(',')
                    .map(|o| o.trim().to_string())
                    .filter(|o| !o.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let methods = env::var("CORS_ALLOWED_METHODS")
            .ok()
            .map(|s| {
                s.split(',')
                    .map(|m| m.trim().to_string())
                    .filter(|m| !m.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| {
                DEFAULT_CORS_ALLOWED_METHODS
                    .split(',')
                    .map(|m| m.trim().to_string())
                    .collect()
            });

        let headers = env::var("CORS_ALLOWED_HEADERS")
            .ok()
            .map(|s| {
                s.split(',')
                    .map(|h| h.trim().to_string())
                    .filter(|h| !h.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let allow_credentials = env_bool("CORS_ALLOW_CREDENTIALS", true);

        Self {
            allowed_origins: origins,
            allowed_methods: methods,
            allowed_headers: headers,
            allow_credentials,
        }
    }
}

/// Full-text search (Search) configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchConfig {
    pub driver: String,
    pub meilisearch_host: String,
    pub meilisearch_api_key: Option<String>,
}

impl Default for SearchConfig {
    fn default() -> Self {
        let meilisearch_host = env::var("MEILISEARCH_HOST")
            .or_else(|_| env::var("MEILISEARCH_URL"))
            .unwrap_or_else(|_| DEFAULT_MEILISEARCH_HOST.to_string());
        let meilisearch_api_key = env::var("MEILISEARCH_KEY")
            .or_else(|_| env::var("MEILISEARCH_API_KEY"))
            .ok()
            .filter(|s| !s.trim().is_empty());
        Self {
            driver: env_or("SEARCH_DRIVER", DEFAULT_SEARCH_DRIVER),
            meilisearch_host,
            meilisearch_api_key,
        }
    }
}

/// Security and HTTP protection configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityConfig {
    pub body_limit_bytes: usize,
    pub hsts_max_age_secs: u64,
    pub hsts_include_subdomains: bool,
    pub frame_options: String,
    pub referrer_policy: String,
    pub permissions_policy: String,
    pub coop: Option<String>,
    pub coep: Option<String>,
    pub corp: Option<String>,
    pub alt_svc: Option<String>,
    pub csp: Option<String>,
}

impl SecurityConfig {
    /// Configure custom Content-Security-Policy directive string.
    pub fn with_csp(mut self, csp: impl Into<String>) -> Self {
        self.csp = Some(csp.into());
        self
    }
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            body_limit_bytes: env_parse("APP_BODY_LIMIT_BYTES", DEFAULT_BODY_LIMIT_BYTES)
                .unwrap_or(DEFAULT_BODY_LIMIT_BYTES),
            hsts_max_age_secs: env_parse("SECURITY_HSTS_MAX_AGE", DEFAULT_HSTS_MAX_AGE_SECS)
                .unwrap_or(DEFAULT_HSTS_MAX_AGE_SECS),
            hsts_include_subdomains: env_bool("SECURITY_HSTS_SUBDOMAINS", true),
            frame_options: env_or("SECURITY_FRAME_OPTIONS", DEFAULT_FRAME_OPTIONS),
            referrer_policy: env_or("SECURITY_REFERRER_POLICY", DEFAULT_REFERRER_POLICY),
            permissions_policy: env_or("SECURITY_PERMISSIONS_POLICY", DEFAULT_PERMISSIONS_POLICY),
            coop: std::env::var("SECURITY_COOP").ok().or_else(|| Some(DEFAULT_COOP.to_string())),
            coep: std::env::var("SECURITY_COEP").ok(),
            corp: std::env::var("SECURITY_CORP").ok().or_else(|| Some(DEFAULT_CORP.to_string())),
            alt_svc: std::env::var("SECURITY_ALT_SVC").ok().or_else(|| Some(DEFAULT_ALT_SVC.to_string())),
            csp: std::env::var("SECURITY_CSP").ok().filter(|s| !s.trim().is_empty()),
        }
    }
}

/// Unified application configuration schema (Zod / Next.js inspired).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    pub server: ServerConfig,
    pub database: DatabaseConfig,
    pub auth: AuthConfig,
    pub queue: QueueConfig,
    pub storage: StorageConfig,
    pub mail: MailConfig,
    pub cache: CacheConfig,
    pub limiter: LimiterConfig,
    pub i18n: I18nConfig,
    pub cors: CorsConfig,
    pub search: SearchConfig,
    pub security: SecurityConfig,
}

impl AppConfig {
    /// Load `.env` file (if present) and build typed configuration with Fail-Fast validation.
    pub fn from_env() -> Result<Self> {
        let _ = dotenvy::dotenv();
        Self::from_process_env()
    }

    pub fn from_process_env() -> Result<Self> {
        let env_type = match env::var("APP_ENV") {
            Ok(v) => Env::parse(&v),
            Err(_) => Env::Local,
        };

        let is_prod = env_type.is_production();

        let server = ServerConfig {
            name: env_or("APP_NAME", DEFAULT_APP_NAME),
            env: env_type,
            debug: if is_prod {
                false
            } else {
                env_bool("APP_DEBUG", true)
            },
            host: env_or("APP_HOST", DEFAULT_HOST),
            port: env_parse("APP_PORT", DEFAULT_PORT)?,
            log_level: env_or("LOG_LEVEL", DEFAULT_LOG_LEVEL),
            trusted_proxies: parse_trusted_proxies_from_env(),
        };

        let database = DatabaseConfig {
            url: env::var("DATABASE_URL")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            read_replica_url: env::var("DATABASE_READ_URL")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            max_connections: env_parse("DB_MAX_CONNECTIONS", DEFAULT_DB_MAX_CONNECTIONS)?,
            min_connections: env_parse("DB_MIN_CONNECTIONS", DEFAULT_DB_MIN_CONNECTIONS)?,
            connect_timeout_secs: env_parse("DB_CONNECT_TIMEOUT", DEFAULT_DB_CONNECT_TIMEOUT_SECS)?,
            sqlx_logging: env_bool("DB_LOGGING", false),
        };

        let auth = AuthConfig {
            token_ttl_secs: Some(env_parse("AUTH_TOKEN_TTL_SECS", DEFAULT_TOKEN_TTL_SECS)?),
            session_max_age_secs: env_parse("AUTH_SESSION_MAX_AGE_SECS", DEFAULT_SESSION_TTL_SECS)?,
            remember_me_max_age_secs: env_parse(
                "AUTH_REMEMBER_ME_MAX_AGE_SECS",
                DEFAULT_REMEMBER_ME_MAX_AGE_SECS,
            )?,
            reset_token_ttl_secs: env_parse(
                "AUTH_RESET_TOKEN_TTL_SECS",
                DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS,
            )?,
            cookie_name: env_or("AUTH_COOKIE_NAME", DEFAULT_SESSION_COOKIE_NAME),
            cookie_path: env_or("AUTH_COOKIE_PATH", DEFAULT_AUTH_COOKIE_PATH),
            cookie_same_site: env_or("AUTH_COOKIE_SAME_SITE", DEFAULT_AUTH_COOKIE_SAME_SITE),
            cookie_domain: env::var("AUTH_COOKIE_DOMAIN")
                .ok()
                .filter(|d| !d.trim().is_empty()),
        };

        let queue = QueueConfig {
            driver: resolve_queue_driver_from_env(),
            default_queue: resolve_queue_name_from_env(),
            max_retries: env_parse("QUEUE_MAX_RETRIES", DEFAULT_QUEUE_MAX_RETRIES)?,
            base_backoff_ms: env_parse("QUEUE_BACKOFF_MS", DEFAULT_QUEUE_BACKOFF_MS)?,
        };

        let storage = StorageConfig {
            default_disk: env_or("STORAGE_DISK", DEFAULT_STORAGE_DISK),
            local_root: env_or("STORAGE_ROOT", DEFAULT_STORAGE_ROOT),
        };

        let mail = MailConfig {
            driver: env_or("MAIL_DRIVER", DEFAULT_MAIL_DRIVER),
            from_address: env_or("MAIL_FROM_ADDRESS", DEFAULT_MAIL_FROM_ADDRESS),
            from_name: env_or("MAIL_FROM_NAME", &server.name),
        };

        let cache = CacheConfig {
            driver: env_or("CACHE_DRIVER", DEFAULT_CACHE_DRIVER),
            redis_url: env::var("REDIS_URL").ok().filter(|s| !s.trim().is_empty()),
            prefix: env_or("CACHE_PREFIX", DEFAULT_CACHE_PREFIX),
            default_ttl_secs: env_parse("CACHE_TTL_SECS", DEFAULT_CACHE_TTL_SECS)?,
        };
        let limiter = LimiterConfig {
            max: resolve_limiter_max_from_env()?,
            window_secs: resolve_limiter_window_from_env()?,
        };
        let i18n = I18nConfig::default();
        let cors = CorsConfig::from_env();
        let search = SearchConfig::default();
        let security = SecurityConfig {
            body_limit_bytes: env_parse("APP_BODY_LIMIT_BYTES", DEFAULT_BODY_LIMIT_BYTES)?,
            hsts_max_age_secs: env_parse("SECURITY_HSTS_MAX_AGE", DEFAULT_HSTS_MAX_AGE_SECS)?,
            ..SecurityConfig::default()
        };

        Ok(Self {
            server,
            database,
            auth,
            queue,
            storage,
            mail,
            cache,
            limiter,
            i18n,
            cors,
            search,
            security,
        })
    }
}

impl From<AppConfig> for Config {
    fn from(app: AppConfig) -> Self {
        Self {
            app_name: app.server.name,
            env: app.server.env,
            debug: app.server.debug,
            host: app.server.host,
            port: app.server.port,
            log_level: app.server.log_level,
            database_url: app.database.url,
            trusted_proxies: app.server.trusted_proxies,
        }
    }
}

impl From<Config> for AppConfig {
    fn from(cfg: Config) -> Self {
        Self {
            server: ServerConfig {
                name: cfg.app_name,
                env: cfg.env,
                debug: cfg.debug,
                host: cfg.host,
                port: cfg.port,
                log_level: cfg.log_level,
                trusted_proxies: cfg.trusted_proxies,
            },
            database: DatabaseConfig {
                url: cfg.database_url,
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_app_config_defaults() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.server.name, "Syathir");
        assert_eq!(cfg.server.port, 8000);
        assert_eq!(cfg.database.max_connections, 10);
        assert_eq!(cfg.queue.default_queue, "default");
        assert_eq!(cfg.storage.default_disk, "local");
        assert_eq!(cfg.mail.driver, "log");
        assert_eq!(cfg.search.driver, "memory");
    }

    #[test]
    fn test_env_helpers() {
        assert_eq!(env_or("NON_EXISTENT_KEY_XYZ", "fallback"), "fallback");
        assert_eq!(env_parse("NON_EXISTENT_PORT_XYZ", 3000).unwrap(), 3000);
        assert!(env_required("NON_EXISTENT_REQUIRED_KEY_XYZ").is_err());
    }

    #[test]
    fn test_config_roundtrip_conversion() {
        let app = AppConfig::default();
        let legacy: Config = app.clone().into();
        assert_eq!(legacy.app_name, app.server.name);
        assert_eq!(legacy.port, app.server.port);

        let roundtrip: AppConfig = legacy.into();
        assert_eq!(roundtrip.server.name, app.server.name);
        assert_eq!(roundtrip.server.port, app.server.port);
    }

    #[test]
    fn test_try_listen_addr_fail_fast() {
        let valid_cfg = Config {
            host: "192.168.1.100".to_string(),
            port: 8080,
            ..Default::default()
        };
        let addr = valid_cfg.try_listen_addr().unwrap();
        assert_eq!(addr.to_string(), "192.168.1.100:8080");

        let invalid_cfg = Config {
            host: "invalid-ip-string".to_string(),
            port: 8080,
            ..Default::default()
        };
        assert!(invalid_cfg.try_listen_addr().is_err());
        // listen_addr fallback maintains backwards compatibility
        let fallback = invalid_cfg.listen_addr();
        assert_eq!(fallback.to_string(), "127.0.0.1:8080");
    }
}
