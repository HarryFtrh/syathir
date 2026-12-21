use std::collections::BTreeMap;
use std::env;
use std::net::SocketAddr;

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

    pub fn from_env() -> Self {
        match env::var("APP_ENV") {
            Ok(v) => Self::parse(&v),
            Err(_) => Self::Local,
        }
    }

    pub fn is_production(self) -> bool {
        matches!(self, Self::Production)
    }

    pub fn is_production_like(self) -> bool {
        matches!(self, Self::Production | Self::Staging)
    }
}

pub fn is_production_like() -> bool {
    Env::from_env().is_production_like()
}

pub const DEFAULT_PROBLEM_BASE_URI: &str = "https://syathir.dev/problems";

pub const DEFAULT_SQL_TRACE_MAX_ENTRIES: usize = 100;
pub const MIN_SQL_TRACE_MAX_ENTRIES: usize = 10;
pub const MAX_SQL_TRACE_MAX_ENTRIES: usize = 5000;

pub fn sql_trace_max_entries() -> usize {
    env_parse("SQL_TRACE_MAX_ENTRIES", DEFAULT_SQL_TRACE_MAX_ENTRIES)
        .unwrap_or(DEFAULT_SQL_TRACE_MAX_ENTRIES)
        .clamp(MIN_SQL_TRACE_MAX_ENTRIES, MAX_SQL_TRACE_MAX_ENTRIES)
}

pub const DEFAULT_HOST: &str = "127.0.0.1";

pub const DEFAULT_PORT: u16 = 8000;

pub const DEFAULT_APP_NAME: &str = "Syathir";

pub const DEFAULT_LOG_LEVEL: &str = "info,syathir=debug";

pub const DEFAULT_TOKEN_TTL_SECS: u64 = 30 * 86_400;

pub const DEFAULT_SESSION_TTL_SECS: u64 = 86_400;

pub const DEFAULT_DB_MAX_CONNECTIONS: u32 = 10;

pub const DEFAULT_DB_MIN_CONNECTIONS: u32 = 1;

pub const DEFAULT_DB_CONNECT_TIMEOUT_SECS: u64 = 8;

pub const DEFAULT_DB_IDLE_TIMEOUT_SECS: u64 = 300;

pub const DEFAULT_DB_MAX_LIFETIME_SECS: u64 = 1800;

pub const DEFAULT_QUEUE_MAX_RETRIES: u32 = 3;

pub const DEFAULT_QUEUE_BACKOFF_MS: u64 = 100;

pub const DEFAULT_MAIL_FROM_ADDRESS: &str = "no-reply@example.localhost";

pub const DEFAULT_BODY_LIMIT_BYTES: usize = 10 * 1024 * 1024;

pub const DEFAULT_HSTS_MAX_AGE_SECS: u64 = 31_536_000;

pub const DEFAULT_PERMISSIONS_POLICY: &str = "geolocation=(), camera=(), microphone=()";

pub const DEFAULT_COOP: &str = "same-origin";

pub const DEFAULT_CORP: &str = "same-origin";

pub const DEFAULT_ALT_SVC: &str = "h3=\":443\"; ma=86400";

pub const DEFAULT_REFERRER_POLICY: &str = "strict-origin-when-cross-origin";

pub const DEFAULT_FRAME_OPTIONS: &str = "SAMEORIGIN";

pub const DEFAULT_REMEMBER_ME_MAX_AGE_SECS: u64 = DEFAULT_TOKEN_TTL_SECS;

pub const DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS: u64 = 3_600;

pub const DEFAULT_IDEMPOTENCY_TTL_SECS: u64 = 86_400;

pub const DEFAULT_RATE_LIMIT_MAX: u32 = 60;

pub const DEFAULT_RATE_LIMIT_WINDOW_SECS: u64 = 60;

pub const DEFAULT_RATE_LIMIT_KEY_BY: &str = "identity";

pub const DEFAULT_RATE_LIMIT_FALLBACK_KEY: &str = "unknown_client";

pub const DEFAULT_CSRF_COOKIE_NAME: &str = "_syathir_csrf";

pub const DEFAULT_CSRF_HEADER_NAME: &str = "csrf-token";

pub const DEFAULT_CSRF_COOKIE_PATH: &str = "/";

pub const DEFAULT_STORAGE_DISK: &str = "local";

pub const DEFAULT_STORAGE_ROOT: &str = "storage/app";

pub const DEFAULT_STORAGE_DIR: &str = "storage";

pub const DEFAULT_SESSION_COOKIE_NAME: &str = "_syathir_session";

pub const DEFAULT_QUEUE_DRIVER: &str = "memory";

pub const DEFAULT_QUEUE_NAME: &str = "default";

pub const DEFAULT_QUEUE_PREFIX: &str = "syathir_queue";

pub const DEFAULT_QUEUE_TABLE_NAME: &str = "_syathir_jobs";

pub const DEFAULT_REQUEST_ID_HEADER: &str = "request-id";

pub const DEFAULT_CACHE_DRIVER: &str = "memory";

pub const DEFAULT_CACHE_PREFIX: &str = "syathir_cache";

pub const DEFAULT_CACHE_TTL_SECS: u64 = 3_600;

pub const DEFAULT_SIGNED_URL_EXPIRES_PARAM: &str = "expires";

pub const DEFAULT_SIGNED_URL_SIGNATURE_PARAM: &str = "signature";

pub const DEFAULT_SQLITE_FILENAME: &str = "syathir.sqlite";

pub const DEFAULT_DATABASE_DIR: &str = "database";

pub const DEFAULT_MAIL_DRIVER: &str = "log";

pub const DEFAULT_LOCALE: &str = "en";

pub const DEFAULT_FALLBACK_LOCALE: &str = "en";

pub const DEFAULT_INERTIA_VERSION: &str = "1.0.0";

pub const DEFAULT_AUTH_THROTTLE_MAX_ATTEMPTS: u32 = 5;

pub const DEFAULT_AUTH_THROTTLE_WINDOW_SECS: u64 = 60;

pub const DEFAULT_AUTH_THROTTLE_LOCKOUT_SECS: u64 = 900;

pub const DEFAULT_NOTIFICATIONS_TABLE_NAME: &str = "_syathir_notifications";

pub const DEFAULT_SEARCH_DRIVER: &str = "memory";

pub const DEFAULT_MEILISEARCH_HOST: &str = "http://localhost:7700";

pub const DEFAULT_ELASTICSEARCH_URL: &str = "http://localhost:9200";

pub const DEFAULT_OPENSEARCH_URL: &str = "http://localhost:9200";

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

fn parse_bool(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

pub fn env_or(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_string())
}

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

pub fn env_required(key: &str) -> Result<String> {
    match env::var(key) {
        Ok(v) if !v.trim().is_empty() => Ok(v),
        _ => Err(SyathirError::Config(format!(
            "Missing required environment variable `{key}`"
        ))),
    }
}

pub fn env_bool(key: &str, default: bool) -> bool {
    match env::var(key) {
        Ok(v) => parse_bool(&v),
        Err(_) => default,
    }
}

/// Resolve `APP_KEY` from the environment, failing closed in production if missing or blank,
/// or calling `dev_fallback` in non-production environments.
pub fn resolve_app_secret_with<F>(purpose: &str, dev_fallback: F) -> Result<String>
where
    F: FnOnce() -> String,
{
    if let Ok(key) = env::var("APP_KEY") {
        let trimmed = key.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if crate::is_production() {
        return Err(SyathirError::Config(format!(
            "APP_KEY must be set in production for {purpose}"
        )));
    }
    Ok(dev_fallback())
}

/// Resolve `APP_KEY` from the environment, failing closed in production if missing or blank,
/// or returning `dev_fallback` in non-production environments.
pub fn resolve_app_secret(purpose: &str, dev_fallback: &str) -> Result<String> {
    resolve_app_secret_with(purpose, || dev_fallback.to_string())
}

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

impl ServerConfig {
    pub fn try_listen_addr(&self) -> Result<SocketAddr> {
        let ip: std::net::IpAddr = self
            .host
            .parse()
            .map_err(|e| SyathirError::Config(format!("Invalid APP_HOST `{}`: {e}", self.host)))?;
        Ok(SocketAddr::from((ip, self.port)))
    }

    pub fn listen_addr(&self) -> SocketAddr {
        let fallback_ip = DEFAULT_HOST
            .parse::<std::net::IpAddr>()
            .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
        self.try_listen_addr()
            .unwrap_or_else(|_| SocketAddr::from((fallback_ip, self.port)))
    }

    pub fn is_debug(&self) -> bool {
        self.debug && !self.env.is_production()
    }
}

fn resolve_server_debug(env_type: Env) -> bool {
    if env_type.is_production() {
        false
    } else {
        env_bool("APP_DEBUG", true)
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        let env = Env::from_env();
        Self {
            name: env_or("APP_NAME", DEFAULT_APP_NAME),
            env,
            debug: resolve_server_debug(env),
            host: env_or("APP_HOST", DEFAULT_HOST),
            port: env_parse("APP_PORT", DEFAULT_PORT).unwrap_or(DEFAULT_PORT),
            log_level: env_or("LOG_LEVEL", DEFAULT_LOG_LEVEL),
            trusted_proxies: parse_trusted_proxies_from_env(),
        }
    }
}

pub const DEFAULT_SQLITE_BUSY_TIMEOUT_SECS: u64 = 5;
pub const DEFAULT_SQLITE_JOURNAL_MODE: &str = "wal";

#[derive(Clone, Serialize, Deserialize)]
pub struct DatabaseConfig {
    pub url: Option<String>,
    pub read_replica_url: Option<String>,
    pub max_connections: u32,
    pub min_connections: u32,
    pub connect_timeout_secs: u64,
    pub idle_timeout_secs: u64,
    pub max_lifetime_secs: u64,
    pub sqlx_logging: bool,
    pub sqlite_foreign_keys: bool,
    pub sqlite_busy_timeout_secs: u64,
    pub sqlite_journal_mode: String,
    pub sqlite_filename: String,
}

impl std::fmt::Debug for DatabaseConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DatabaseConfig")
            .field("url", &self.url.as_ref().map(|_| "[REDACTED]"))
            .field(
                "read_replica_url",
                &self.read_replica_url.as_ref().map(|_| "[REDACTED]"),
            )
            .field("max_connections", &self.max_connections)
            .field("min_connections", &self.min_connections)
            .field("connect_timeout_secs", &self.connect_timeout_secs)
            .field("idle_timeout_secs", &self.idle_timeout_secs)
            .field("max_lifetime_secs", &self.max_lifetime_secs)
            .field("sqlx_logging", &self.sqlx_logging)
            .field("sqlite_foreign_keys", &self.sqlite_foreign_keys)
            .field("sqlite_busy_timeout_secs", &self.sqlite_busy_timeout_secs)
            .field("sqlite_journal_mode", &self.sqlite_journal_mode)
            .field("sqlite_filename", &self.sqlite_filename)
            .finish()
    }
}

fn resolve_replica_url_from_env() -> Option<String> {
    env::var("DATABASE_REPLICA_URL")
        .or_else(|_| env::var("DATABASE_READ_URL"))
        .ok()
        .filter(|s| !s.trim().is_empty())
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            url: env::var("DATABASE_URL")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            read_replica_url: resolve_replica_url_from_env(),
            max_connections: env_parse("DB_MAX_CONNECTIONS", DEFAULT_DB_MAX_CONNECTIONS)
                .unwrap_or(DEFAULT_DB_MAX_CONNECTIONS),
            min_connections: env_parse("DB_MIN_CONNECTIONS", DEFAULT_DB_MIN_CONNECTIONS)
                .unwrap_or(DEFAULT_DB_MIN_CONNECTIONS),
            connect_timeout_secs: env_parse("DB_CONNECT_TIMEOUT", DEFAULT_DB_CONNECT_TIMEOUT_SECS)
                .unwrap_or(DEFAULT_DB_CONNECT_TIMEOUT_SECS),
            idle_timeout_secs: env_parse("DB_IDLE_TIMEOUT_SECS", DEFAULT_DB_IDLE_TIMEOUT_SECS)
                .unwrap_or(DEFAULT_DB_IDLE_TIMEOUT_SECS),
            max_lifetime_secs: env_parse("DB_MAX_LIFETIME_SECS", DEFAULT_DB_MAX_LIFETIME_SECS)
                .unwrap_or(DEFAULT_DB_MAX_LIFETIME_SECS),
            sqlx_logging: env_bool("DB_LOGGING", false),
            sqlite_foreign_keys: env_bool("DB_SQLITE_FOREIGN_KEYS", true),
            sqlite_busy_timeout_secs: env_parse(
                "DB_SQLITE_BUSY_TIMEOUT_SECS",
                DEFAULT_SQLITE_BUSY_TIMEOUT_SECS,
            )
            .unwrap_or(DEFAULT_SQLITE_BUSY_TIMEOUT_SECS),
            sqlite_journal_mode: env_or("DB_SQLITE_JOURNAL_MODE", DEFAULT_SQLITE_JOURNAL_MODE),
            sqlite_filename: env_or("SQLITE_FILENAME", DEFAULT_SQLITE_FILENAME),
        }
    }
}

impl DatabaseConfig {
    /// Resolve the SQLite database file path relative to `app_root` using [`Self::sqlite_filename`].
    pub fn sqlite_file_path(&self, app_root: impl AsRef<std::path::Path>) -> std::path::PathBuf {
        let filename = self.sqlite_filename.trim();
        let name = if filename.is_empty() {
            DEFAULT_SQLITE_FILENAME
        } else {
            filename
        };
        app_root.as_ref().join(DEFAULT_DATABASE_DIR).join(name)
    }
}

pub const DEFAULT_AUTH_COOKIE_PATH: &str = "/";
pub const DEFAULT_AUTH_COOKIE_SAME_SITE: &str = "Lax";
pub const DEFAULT_AUTH_MIN_PASSWORD_LENGTH: usize = 8;
pub const DEFAULT_AUTH_MOUNT_PREFIX: &str = "/auth";
pub const DEFAULT_AUTH_INTROSPECT_SCOPE: &str = "read write";

pub const DEFAULT_INTROSPECT_ROLES: &[&str] = &["admin", "super_admin", "service", "introspect"];
pub const DEFAULT_INTROSPECT_PERMISSIONS: &[&str] = &["auth.introspect", "*"];

fn default_introspect_roles() -> Vec<String> {
    DEFAULT_INTROSPECT_ROLES
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

fn default_introspect_permissions() -> Vec<String> {
    DEFAULT_INTROSPECT_PERMISSIONS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

fn parse_csv_env_or(key: &str, default_fn: fn() -> Vec<String>) -> Vec<String> {
    match env::var(key) {
        Ok(raw) => raw
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        Err(_) => default_fn(),
    }
}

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
    pub min_password_length: usize,
    pub introspect_roles: Vec<String>,
    pub introspect_permissions: Vec<String>,
    pub introspect_scope: String,
    pub mount_prefix: String,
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
            min_password_length: env_parse("AUTH_MIN_PASSWORD_LENGTH", DEFAULT_AUTH_MIN_PASSWORD_LENGTH)
                .unwrap_or(DEFAULT_AUTH_MIN_PASSWORD_LENGTH)
                .max(1),
            introspect_roles: parse_csv_env_or("AUTH_INTROSPECT_ROLES", default_introspect_roles),
            introspect_permissions: parse_csv_env_or(
                "AUTH_INTROSPECT_PERMISSIONS",
                default_introspect_permissions,
            ),
            introspect_scope: env_or("AUTH_INTROSPECT_SCOPE", DEFAULT_AUTH_INTROSPECT_SCOPE),
            mount_prefix: env_or("AUTH_MOUNT_PREFIX", DEFAULT_AUTH_MOUNT_PREFIX),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueConfig {
    pub driver: String,
    pub default_queue: String,
    pub table_name: String,
    pub prefix: String,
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
            table_name: env_or("QUEUE_TABLE", DEFAULT_QUEUE_TABLE_NAME),
            prefix: env_or("QUEUE_PREFIX", DEFAULT_QUEUE_PREFIX),
            max_retries: env_parse("QUEUE_MAX_RETRIES", DEFAULT_QUEUE_MAX_RETRIES)
                .unwrap_or(DEFAULT_QUEUE_MAX_RETRIES),
            base_backoff_ms: env_parse("QUEUE_BACKOFF_MS", DEFAULT_QUEUE_BACKOFF_MS)
                .unwrap_or(DEFAULT_QUEUE_BACKOFF_MS),
        }
    }
}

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

#[derive(Clone, Serialize, Deserialize)]
pub struct CacheConfig {
    pub driver: String,
    pub redis_url: Option<String>,
    pub prefix: String,
    pub default_ttl_secs: u64,
}

impl std::fmt::Debug for CacheConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CacheConfig")
            .field("driver", &self.driver)
            .field("redis_url", &self.redis_url.as_ref().map(|_| "[REDACTED]"))
            .field("prefix", &self.prefix)
            .field("default_ttl_secs", &self.default_ttl_secs)
            .finish()
    }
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LimiterConfig {
    pub max: u32,
    pub window_secs: u64,
    #[serde(default = "default_limiter_key_by")]
    pub key_by: String,
}

fn default_limiter_key_by() -> String {
    DEFAULT_RATE_LIMIT_KEY_BY.to_string()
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

fn resolve_limiter_key_by_from_env() -> String {
    if let Ok(v) = env::var("LIMITER_KEY") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(v) = env::var("RATE_LIMIT_KEY") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    default_limiter_key_by()
}

impl Default for LimiterConfig {
    fn default() -> Self {
        Self {
            max: resolve_limiter_max_from_env().unwrap_or(DEFAULT_RATE_LIMIT_MAX),
            window_secs: resolve_limiter_window_from_env()
                .unwrap_or(DEFAULT_RATE_LIMIT_WINDOW_SECS),
            key_by: resolve_limiter_key_by_from_env(),
        }
    }
}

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

#[derive(Clone, Serialize, Deserialize)]
pub struct SearchConfig {
    pub driver: String,
    pub meilisearch_host: String,
    pub meilisearch_api_key: Option<String>,
    pub elasticsearch_url: String,
    pub elasticsearch_api_key: Option<String>,
    pub elasticsearch_user: Option<String>,
    pub elasticsearch_password: Option<String>,
    pub opensearch_url: String,
    pub opensearch_api_key: Option<String>,
    pub opensearch_user: Option<String>,
    pub opensearch_password: Option<String>,
    pub opensearch_tls_insecure: bool,
}

impl std::fmt::Debug for SearchConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchConfig")
            .field("driver", &self.driver)
            .field("meilisearch_host", &self.meilisearch_host)
            .field(
                "meilisearch_api_key",
                &self.meilisearch_api_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field("elasticsearch_url", &self.elasticsearch_url)
            .field(
                "elasticsearch_api_key",
                &self.elasticsearch_api_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field("elasticsearch_user", &self.elasticsearch_user)
            .field(
                "elasticsearch_password",
                &self.elasticsearch_password.as_ref().map(|_| "[REDACTED]"),
            )
            .field("opensearch_url", &self.opensearch_url)
            .field(
                "opensearch_api_key",
                &self.opensearch_api_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field("opensearch_user", &self.opensearch_user)
            .field(
                "opensearch_password",
                &self.opensearch_password.as_ref().map(|_| "[REDACTED]"),
            )
            .field("opensearch_tls_insecure", &self.opensearch_tls_insecure)
            .finish()
    }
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
        let elasticsearch_url = env::var("ELASTICSEARCH_URL")
            .or_else(|_| env::var("ELASTICSEARCH_HOST"))
            .unwrap_or_else(|_| DEFAULT_ELASTICSEARCH_URL.to_string());
        let elasticsearch_api_key = env::var("ELASTICSEARCH_API_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let elasticsearch_user = env::var("ELASTICSEARCH_USER")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let elasticsearch_password = env::var("ELASTICSEARCH_PASSWORD")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let opensearch_url = env::var("OPENSEARCH_URL")
            .or_else(|_| env::var("OPENSEARCH_HOST"))
            .unwrap_or_else(|_| DEFAULT_OPENSEARCH_URL.to_string());
        let opensearch_api_key = env::var("OPENSEARCH_API_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let opensearch_user = env::var("OPENSEARCH_USER")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let opensearch_password = env::var("OPENSEARCH_PASSWORD")
            .or_else(|_| env::var("OPENSEARCH_INITIAL_ADMIN_PASSWORD"))
            .ok()
            .filter(|s| !s.trim().is_empty());
        let opensearch_tls_insecure = env::var("OPENSEARCH_TLS_INSECURE")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);
        Self {
            driver: env_or("SEARCH_DRIVER", DEFAULT_SEARCH_DRIVER),
            meilisearch_host,
            meilisearch_api_key,
            elasticsearch_url,
            elasticsearch_api_key,
            elasticsearch_user,
            elasticsearch_password,
            opensearch_url,
            opensearch_api_key,
            opensearch_user,
            opensearch_password,
            opensearch_tls_insecure,
        }
    }
}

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
            coop: match std::env::var("SECURITY_COOP") {
                Ok(v) => {
                    let t = v.trim();
                    (!t.is_empty()).then(|| t.to_string())
                }
                Err(_) => Some(DEFAULT_COOP.to_string()),
            },
            coep: std::env::var("SECURITY_COEP").ok().filter(|s| !s.trim().is_empty()),
            corp: match std::env::var("SECURITY_CORP") {
                Ok(v) => {
                    let t = v.trim();
                    (!t.is_empty()).then(|| t.to_string())
                }
                Err(_) => Some(DEFAULT_CORP.to_string()),
            },
            alt_svc: match std::env::var("SECURITY_ALT_SVC") {
                Ok(v) => {
                    let t = v.trim();
                    (!t.is_empty()).then(|| t.to_string())
                }
                Err(_) => Some(DEFAULT_ALT_SVC.to_string()),
            },
            csp: std::env::var("SECURITY_CSP").ok().filter(|s| !s.trim().is_empty()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationsConfig {
    pub table_name: String,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            table_name: env_or("NOTIFICATIONS_TABLE", DEFAULT_NOTIFICATIONS_TABLE_NAME),
        }
    }
}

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
    pub notifications: NotificationsConfig,
}

struct MapLookup<'a>(&'a BTreeMap<String, String>);

impl<'a> MapLookup<'a> {
    fn var(&self, key: &str) -> Option<&'a str> {
        self.0.get(key).map(String::as_str)
    }

    fn var_non_empty(&self, key: &str) -> Option<String> {
        self.var(key)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    }

    fn or(&self, key: &str, default: &str) -> String {
        self.var(key).unwrap_or(default).to_string()
    }

    fn parse<T>(&self, key: &str, default: T) -> Result<T>
    where
        T: std::str::FromStr,
        T::Err: std::fmt::Display,
    {
        match self.var(key) {
            Some(v) => v.parse::<T>().map_err(|e| {
                SyathirError::Config(format!("Invalid environment variable `{key}={v}`: {e}"))
            }),
            None => Ok(default),
        }
    }

    fn bool(&self, key: &str, default: bool) -> bool {
        match self.var(key) {
            Some(v) => parse_bool(v),
            None => default,
        }
    }

    fn csv_or(&self, key: &str, default_fn: fn() -> Vec<String>) -> Vec<String> {
        match self.var(key) {
            Some(raw) => raw
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            None => default_fn(),
        }
    }
}

impl AppConfig {
    pub fn try_listen_addr(&self) -> Result<SocketAddr> {
        self.server.try_listen_addr()
    }

    pub fn listen_addr(&self) -> SocketAddr {
        self.server.listen_addr()
    }

    pub fn from_env() -> Result<Self> {
        let mut map = BTreeMap::new();
        if let Ok(iter) = dotenvy::dotenv_iter() {
            for item in iter.flatten() {
                map.insert(item.0, item.1);
            }
        }
        for (k, v) in env::vars() {
            map.insert(k, v);
        }
        Self::from_map(&map)
    }

    pub fn from_process_env() -> Result<Self> {
        let map: BTreeMap<String, String> = env::vars().collect();
        Self::from_map(&map)
    }

    /// Build an [`AppConfig`] purely from a key-value map without reading or mutating
    /// global process environment variables.
    pub fn from_map(map: &BTreeMap<String, String>) -> Result<Self> {
        let m = MapLookup(map);

        let env_type = m
            .var("APP_ENV")
            .map(Env::parse)
            .unwrap_or(Env::Local);

        let trusted_proxies = m
            .var("TRUSTED_PROXIES")
            .or_else(|| m.var("APP_TRUSTED_PROXIES"))
            .map(|raw| {
                raw.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            })
            .filter(|list| !list.is_empty())
            .unwrap_or_else(crate::proxy::default_trusted_proxies);

        let server = ServerConfig {
            name: m.or("APP_NAME", DEFAULT_APP_NAME),
            env: env_type,
            debug: if env_type.is_production() {
                false
            } else {
                m.bool("APP_DEBUG", true)
            },
            host: m.or("APP_HOST", DEFAULT_HOST),
            port: m.parse("APP_PORT", DEFAULT_PORT)?,
            log_level: m.or("LOG_LEVEL", DEFAULT_LOG_LEVEL),
            trusted_proxies,
        };

        let database = DatabaseConfig {
            url: m.var_non_empty("DATABASE_URL"),
            read_replica_url: m
                .var_non_empty("DATABASE_REPLICA_URL")
                .or_else(|| m.var_non_empty("DATABASE_READ_URL")),
            max_connections: m.parse("DB_MAX_CONNECTIONS", DEFAULT_DB_MAX_CONNECTIONS)?,
            min_connections: m.parse("DB_MIN_CONNECTIONS", DEFAULT_DB_MIN_CONNECTIONS)?,
            connect_timeout_secs: m.parse("DB_CONNECT_TIMEOUT", DEFAULT_DB_CONNECT_TIMEOUT_SECS)?,
            idle_timeout_secs: m.parse("DB_IDLE_TIMEOUT_SECS", DEFAULT_DB_IDLE_TIMEOUT_SECS)?,
            max_lifetime_secs: m.parse("DB_MAX_LIFETIME_SECS", DEFAULT_DB_MAX_LIFETIME_SECS)?,
            sqlx_logging: m.bool("DB_LOGGING", false),
            sqlite_foreign_keys: m.bool("DB_SQLITE_FOREIGN_KEYS", true),
            sqlite_busy_timeout_secs: m.parse(
                "DB_SQLITE_BUSY_TIMEOUT_SECS",
                DEFAULT_SQLITE_BUSY_TIMEOUT_SECS,
            )?,
            sqlite_journal_mode: m.or("DB_SQLITE_JOURNAL_MODE", DEFAULT_SQLITE_JOURNAL_MODE),
            sqlite_filename: m.or("SQLITE_FILENAME", DEFAULT_SQLITE_FILENAME),
        };

        let auth = AuthConfig {
            token_ttl_secs: Some(m.parse("AUTH_TOKEN_TTL_SECS", DEFAULT_TOKEN_TTL_SECS)?),
            session_max_age_secs: m.parse("AUTH_SESSION_MAX_AGE_SECS", DEFAULT_SESSION_TTL_SECS)?,
            remember_me_max_age_secs: m.parse(
                "AUTH_REMEMBER_ME_MAX_AGE_SECS",
                DEFAULT_REMEMBER_ME_MAX_AGE_SECS,
            )?,
            reset_token_ttl_secs: m.parse(
                "AUTH_RESET_TOKEN_TTL_SECS",
                DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS,
            )?,
            cookie_name: m.or("AUTH_COOKIE_NAME", DEFAULT_SESSION_COOKIE_NAME),
            cookie_path: m.or("AUTH_COOKIE_PATH", DEFAULT_AUTH_COOKIE_PATH),
            cookie_same_site: m.or("AUTH_COOKIE_SAME_SITE", DEFAULT_AUTH_COOKIE_SAME_SITE),
            cookie_domain: m.var_non_empty("AUTH_COOKIE_DOMAIN"),
            min_password_length: m
                .parse("AUTH_MIN_PASSWORD_LENGTH", DEFAULT_AUTH_MIN_PASSWORD_LENGTH)?
                .max(1),
            introspect_roles: m.csv_or("AUTH_INTROSPECT_ROLES", default_introspect_roles),
            introspect_permissions: m.csv_or(
                "AUTH_INTROSPECT_PERMISSIONS",
                default_introspect_permissions,
            ),
            introspect_scope: m.or("AUTH_INTROSPECT_SCOPE", DEFAULT_AUTH_INTROSPECT_SCOPE),
            mount_prefix: m.or("AUTH_MOUNT_PREFIX", DEFAULT_AUTH_MOUNT_PREFIX),
        };

        let queue = QueueConfig {
            driver: m
                .var_non_empty("QUEUE_DRIVER")
                .or_else(|| m.var_non_empty("QUEUE_CONNECTION"))
                .unwrap_or_else(|| DEFAULT_QUEUE_DRIVER.to_string()),
            default_queue: m
                .var_non_empty("QUEUE_NAME")
                .or_else(|| m.var_non_empty("QUEUE_DEFAULT"))
                .unwrap_or_else(|| DEFAULT_QUEUE_NAME.to_string()),
            table_name: m.or("QUEUE_TABLE", DEFAULT_QUEUE_TABLE_NAME),
            prefix: m.or("QUEUE_PREFIX", DEFAULT_QUEUE_PREFIX),
            max_retries: m.parse("QUEUE_MAX_RETRIES", DEFAULT_QUEUE_MAX_RETRIES)?,
            base_backoff_ms: m.parse("QUEUE_BACKOFF_MS", DEFAULT_QUEUE_BACKOFF_MS)?,
        };

        let storage = StorageConfig {
            default_disk: m.or("STORAGE_DISK", DEFAULT_STORAGE_DISK),
            local_root: m.or("STORAGE_ROOT", DEFAULT_STORAGE_ROOT),
        };

        let mail = MailConfig {
            driver: m.or("MAIL_DRIVER", DEFAULT_MAIL_DRIVER),
            from_address: m.or("MAIL_FROM_ADDRESS", DEFAULT_MAIL_FROM_ADDRESS),
            from_name: m.or("MAIL_FROM_NAME", &server.name),
        };

        let cache = CacheConfig {
            driver: m.or("CACHE_DRIVER", DEFAULT_CACHE_DRIVER),
            redis_url: m.var_non_empty("REDIS_URL"),
            prefix: m.or("CACHE_PREFIX", DEFAULT_CACHE_PREFIX),
            default_ttl_secs: m.parse("CACHE_TTL_SECS", DEFAULT_CACHE_TTL_SECS)?,
        };

        let limiter_max = if m.var("LIMITER_MAX").is_some() {
            m.parse("LIMITER_MAX", DEFAULT_RATE_LIMIT_MAX)?
        } else {
            m.parse("RATE_LIMIT_MAX", DEFAULT_RATE_LIMIT_MAX)?
        };
        let limiter_window = if m.var("LIMITER_WINDOW_SECS").is_some() {
            m.parse("LIMITER_WINDOW_SECS", DEFAULT_RATE_LIMIT_WINDOW_SECS)?
        } else {
            m.parse("RATE_LIMIT_WINDOW_SECS", DEFAULT_RATE_LIMIT_WINDOW_SECS)?
        };
        let limiter_key_by = m
            .var_non_empty("LIMITER_KEY")
            .or_else(|| m.var_non_empty("RATE_LIMIT_KEY"))
            .unwrap_or_else(default_limiter_key_by);
        let limiter = LimiterConfig {
            max: limiter_max,
            window_secs: limiter_window,
            key_by: limiter_key_by,
        };

        let i18n = I18nConfig {
            default_locale: m.or("APP_LOCALE", DEFAULT_LOCALE),
            fallback_locale: m.or("APP_FALLBACK_LOCALE", DEFAULT_FALLBACK_LOCALE),
        };

        let cors = CorsConfig {
            allowed_origins: m
                .var("CORS_ALLOWED_ORIGINS")
                .map(|s| {
                    s.split(',')
                        .map(|o| o.trim().to_string())
                        .filter(|o| !o.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            allowed_methods: m
                .var("CORS_ALLOWED_METHODS")
                .map(|s| {
                    s.split(',')
                        .map(|v| v.trim().to_string())
                        .filter(|v| !v.is_empty())
                        .collect()
                })
                .unwrap_or_else(|| {
                    DEFAULT_CORS_ALLOWED_METHODS
                        .split(',')
                        .map(|v| v.trim().to_string())
                        .collect()
                }),
            allowed_headers: m
                .var("CORS_ALLOWED_HEADERS")
                .map(|s| {
                    s.split(',')
                        .map(|h| h.trim().to_string())
                        .filter(|h| !h.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            allow_credentials: m.bool("CORS_ALLOW_CREDENTIALS", true),
        };

        let search = SearchConfig {
            driver: m.or("SEARCH_DRIVER", DEFAULT_SEARCH_DRIVER),
            meilisearch_host: m
                .var("MEILISEARCH_HOST")
                .or_else(|| m.var("MEILISEARCH_URL"))
                .unwrap_or(DEFAULT_MEILISEARCH_HOST)
                .to_string(),
            meilisearch_api_key: m
                .var_non_empty("MEILISEARCH_KEY")
                .or_else(|| m.var_non_empty("MEILISEARCH_API_KEY")),
            elasticsearch_url: m
                .var("ELASTICSEARCH_URL")
                .or_else(|| m.var("ELASTICSEARCH_HOST"))
                .unwrap_or(DEFAULT_ELASTICSEARCH_URL)
                .to_string(),
            elasticsearch_api_key: m.var_non_empty("ELASTICSEARCH_API_KEY"),
            elasticsearch_user: m.var_non_empty("ELASTICSEARCH_USER"),
            elasticsearch_password: m.var_non_empty("ELASTICSEARCH_PASSWORD"),
            opensearch_url: m
                .var("OPENSEARCH_URL")
                .or_else(|| m.var("OPENSEARCH_HOST"))
                .unwrap_or(DEFAULT_OPENSEARCH_URL)
                .to_string(),
            opensearch_api_key: m.var_non_empty("OPENSEARCH_API_KEY"),
            opensearch_user: m.var_non_empty("OPENSEARCH_USER"),
            opensearch_password: m
                .var_non_empty("OPENSEARCH_PASSWORD")
                .or_else(|| m.var_non_empty("OPENSEARCH_INITIAL_ADMIN_PASSWORD")),
            opensearch_tls_insecure: m
                .var("OPENSEARCH_TLS_INSECURE")
                .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
                .unwrap_or(false),
        };

        let notifications = NotificationsConfig {
            table_name: m.or("NOTIFICATIONS_TABLE", DEFAULT_NOTIFICATIONS_TABLE_NAME),
        };

        let security = SecurityConfig {
            body_limit_bytes: m.parse("APP_BODY_LIMIT_BYTES", DEFAULT_BODY_LIMIT_BYTES)?,
            hsts_max_age_secs: m.parse("SECURITY_HSTS_MAX_AGE", DEFAULT_HSTS_MAX_AGE_SECS)?,
            hsts_include_subdomains: m.bool("SECURITY_HSTS_SUBDOMAINS", true),
            frame_options: m.or("SECURITY_FRAME_OPTIONS", DEFAULT_FRAME_OPTIONS),
            referrer_policy: m.or("SECURITY_REFERRER_POLICY", DEFAULT_REFERRER_POLICY),
            permissions_policy: m.or("SECURITY_PERMISSIONS_POLICY", DEFAULT_PERMISSIONS_POLICY),
            coop: match m.var("SECURITY_COOP") {
                Some(v) => {
                    let t = v.trim();
                    (!t.is_empty()).then(|| t.to_string())
                }
                None => Some(DEFAULT_COOP.to_string()),
            },
            coep: m.var_non_empty("SECURITY_COEP"),
            corp: match m.var("SECURITY_CORP") {
                Some(v) => {
                    let t = v.trim();
                    (!t.is_empty()).then(|| t.to_string())
                }
                None => Some(DEFAULT_CORP.to_string()),
            },
            alt_svc: match m.var("SECURITY_ALT_SVC") {
                Some(v) => {
                    let t = v.trim();
                    (!t.is_empty()).then(|| t.to_string())
                }
                None => Some(DEFAULT_ALT_SVC.to_string()),
            },
            csp: m.var_non_empty("SECURITY_CSP"),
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
            notifications,
        })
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
    fn test_try_listen_addr_fail_fast() {
        let valid_cfg = ServerConfig {
            host: "192.0.2.100".to_string(),
            port: 8080,
            ..Default::default()
        };
        let addr = valid_cfg.try_listen_addr().unwrap();
        assert_eq!(addr.to_string(), "192.0.2.100:8080");

        let invalid_cfg = ServerConfig {
            host: "invalid-ip-string".to_string(),
            port: 8080,
            ..Default::default()
        };
        assert!(invalid_cfg.try_listen_addr().is_err());

        let fallback = invalid_cfg.listen_addr();
        assert_eq!(fallback.to_string(), "127.0.0.1:8080");
    }

    #[test]
    fn test_server_config_is_debug_respects_env() {
        let local_debug = ServerConfig {
            env: Env::Local,
            debug: true,
            ..Default::default()
        };
        assert!(local_debug.is_debug());

        let prod_override = ServerConfig {
            env: Env::Production,
            debug: true,
            ..Default::default()
        };
        assert!(!prod_override.is_debug());
    }
}
