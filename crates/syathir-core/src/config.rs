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
/// Using `.local` domain is intentional — it will be rejected by real SMTP servers, forcing
/// framework users to configure a valid address before deployment.
pub const DEFAULT_MAIL_FROM_ADDRESS: &str = "no-reply@example.localhost";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub app_name: String,
    pub env: Env,
    pub debug: bool,
    pub host: String,
    pub port: u16,
    pub log_level: String,
    pub database_url: Option<String>,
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
        }
    }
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

        Ok(Config {
            app_name,
            env: env_type,
            debug,
            host,
            port,
            log_level,
            database_url,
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

/// Authentication and token session configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthConfig {
    pub token_ttl_secs: Option<u64>,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            token_ttl_secs: Some(
                env_parse("AUTH_TOKEN_TTL_SECS", DEFAULT_TOKEN_TTL_SECS)
                    .unwrap_or(DEFAULT_TOKEN_TTL_SECS),
            ),
        }
    }
}

/// Background queue worker configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueConfig {
    pub default_queue: String,
    pub max_retries: u32,
    pub base_backoff_ms: u64,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            default_queue: env_or("QUEUE_NAME", "default"),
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
            default_disk: env_or("STORAGE_DISK", "local"),
            local_root: env_or("STORAGE_ROOT", "storage/app"),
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
            driver: env_or("MAIL_DRIVER", "log"),
            from_address: env_or("MAIL_FROM_ADDRESS", DEFAULT_MAIL_FROM_ADDRESS),
            from_name: env_or("MAIL_FROM_NAME", DEFAULT_APP_NAME),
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
            token_ttl_secs: env_parse::<u64>("AUTH_TOKEN_TTL_SECS", DEFAULT_TOKEN_TTL_SECS).ok(),
        };

        let queue = QueueConfig {
            default_queue: env_or("QUEUE_NAME", "default"),
            max_retries: env_parse("QUEUE_MAX_RETRIES", DEFAULT_QUEUE_MAX_RETRIES)?,
            base_backoff_ms: env_parse("QUEUE_BACKOFF_MS", DEFAULT_QUEUE_BACKOFF_MS)?,
        };

        let storage = StorageConfig {
            default_disk: env_or("STORAGE_DISK", "local"),
            local_root: env_or("STORAGE_ROOT", "storage/app"),
        };

        let mail = MailConfig {
            driver: env_or("MAIL_DRIVER", "log"),
            from_address: env_or("MAIL_FROM_ADDRESS", DEFAULT_MAIL_FROM_ADDRESS),
            from_name: env_or("MAIL_FROM_NAME", &server.name),
        };

        Ok(Self {
            server,
            database,
            auth,
            queue,
            storage,
            mail,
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
