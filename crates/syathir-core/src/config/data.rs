use serde::{Deserialize, Serialize};

use super::defaults::*;
use super::EnvSource;
use crate::error::Result;

/// Configuration options for `DatabaseConfig` in data.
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

impl DatabaseConfig {
    pub fn from_env() -> Self {
        Self::from_source(&EnvSource::Process, false).unwrap_or_default()
    }

    pub fn sqlite_file_path(&self, app_root: impl AsRef<std::path::Path>) -> std::path::PathBuf {
        let filename = self.sqlite_filename.trim();
        let name = if filename.is_empty() {
            DEFAULT_SQLITE_FILENAME
        } else {
            filename
        };
        app_root.as_ref().join(DEFAULT_DATABASE_DIR).join(name)
    }

    pub(super) fn from_source(src: &EnvSource<'_>, strict: bool) -> Result<Self> {
        Ok(Self {
            url: src.var_non_empty("DATABASE_URL"),
            read_replica_url: src
                .var_non_empty("DATABASE_REPLICA_URL")
                .or_else(|| src.var_non_empty("DATABASE_READ_URL")),
            max_connections: src.parse_mode(
                "DB_MAX_CONNECTIONS",
                DEFAULT_DB_MAX_CONNECTIONS,
                strict,
            )?,
            min_connections: src.parse_mode(
                "DB_MIN_CONNECTIONS",
                DEFAULT_DB_MIN_CONNECTIONS,
                strict,
            )?,
            connect_timeout_secs: src.parse_mode(
                "DB_CONNECT_TIMEOUT",
                DEFAULT_DB_CONNECT_TIMEOUT_SECS,
                strict,
            )?,
            idle_timeout_secs: src.parse_mode(
                "DB_IDLE_TIMEOUT_SECS",
                DEFAULT_DB_IDLE_TIMEOUT_SECS,
                strict,
            )?,
            max_lifetime_secs: src.parse_mode(
                "DB_MAX_LIFETIME_SECS",
                DEFAULT_DB_MAX_LIFETIME_SECS,
                strict,
            )?,
            sqlx_logging: src.bool("DB_LOGGING", false),
            sqlite_foreign_keys: src.bool("DB_SQLITE_FOREIGN_KEYS", true),
            sqlite_busy_timeout_secs: src.parse_mode(
                "DB_SQLITE_BUSY_TIMEOUT_SECS",
                DEFAULT_SQLITE_BUSY_TIMEOUT_SECS,
                strict,
            )?,
            sqlite_journal_mode: src.or("DB_SQLITE_JOURNAL_MODE", DEFAULT_SQLITE_JOURNAL_MODE),
            sqlite_filename: src.or("SQLITE_FILENAME", DEFAULT_SQLITE_FILENAME),
        })
    }
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self::from_source(&EnvSource::Empty, false).unwrap_or_else(|_| unreachable!())
    }
}

/// Configuration options for `QueueConfig` in data.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueConfig {
    pub driver: String,
    pub default_queue: String,
    pub table_name: String,
    pub prefix: String,
    pub max_retries: u32,
    pub base_backoff_ms: u64,
}

impl QueueConfig {
    pub fn from_env() -> Self {
        Self::from_source(&EnvSource::Process, false).unwrap_or_default()
    }

    pub(super) fn from_source(src: &EnvSource<'_>, strict: bool) -> Result<Self> {
        Ok(Self {
            driver: src
                .var_non_empty("QUEUE_DRIVER")
                .or_else(|| src.var_non_empty("QUEUE_CONNECTION"))
                .unwrap_or_else(|| DEFAULT_QUEUE_DRIVER.to_string()),
            default_queue: src
                .var_non_empty("QUEUE_NAME")
                .or_else(|| src.var_non_empty("QUEUE_DEFAULT"))
                .unwrap_or_else(|| DEFAULT_QUEUE_NAME.to_string()),
            table_name: src.or("QUEUE_TABLE", DEFAULT_QUEUE_TABLE_NAME),
            prefix: src.or("QUEUE_PREFIX", DEFAULT_QUEUE_PREFIX),
            max_retries: src.parse_mode("QUEUE_MAX_RETRIES", DEFAULT_QUEUE_MAX_RETRIES, strict)?,
            base_backoff_ms: src.parse_mode(
                "QUEUE_BACKOFF_MS",
                DEFAULT_QUEUE_BACKOFF_MS,
                strict,
            )?,
        })
    }
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self::from_source(&EnvSource::Empty, false).unwrap_or_else(|_| unreachable!())
    }
}

/// Configuration options for `StorageConfig` in data.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageConfig {
    pub default_disk: String,
    pub local_root: String,
}

impl StorageConfig {
    pub fn from_env() -> Self {
        Self::from_source(&EnvSource::Process)
    }

    pub(super) fn from_source(src: &EnvSource<'_>) -> Self {
        Self {
            default_disk: src.or("STORAGE_DISK", DEFAULT_STORAGE_DISK),
            local_root: src.or("STORAGE_ROOT", DEFAULT_STORAGE_ROOT),
        }
    }
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self::from_source(&EnvSource::Empty)
    }
}

/// Configuration options for `CacheConfig` in data.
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

impl CacheConfig {
    pub fn from_env() -> Self {
        Self::from_source(&EnvSource::Process, false).unwrap_or_default()
    }

    pub(super) fn from_source(src: &EnvSource<'_>, strict: bool) -> Result<Self> {
        Ok(Self {
            driver: src.or("CACHE_DRIVER", DEFAULT_CACHE_DRIVER),
            redis_url: src.var_non_empty("REDIS_URL"),
            prefix: src.or("CACHE_PREFIX", DEFAULT_CACHE_PREFIX),
            default_ttl_secs: src.parse_mode("CACHE_TTL_SECS", DEFAULT_CACHE_TTL_SECS, strict)?,
        })
    }
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self::from_source(&EnvSource::Empty, false).unwrap_or_else(|_| unreachable!())
    }
}

/// Configuration options for `SearchConfig` in data.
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
            .field(
                "meilisearch_host",
                &crate::proxy::redact_url_credentials(&self.meilisearch_host),
            )
            .field(
                "meilisearch_api_key",
                &self.meilisearch_api_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "elasticsearch_url",
                &crate::proxy::redact_url_credentials(&self.elasticsearch_url),
            )
            .field(
                "elasticsearch_api_key",
                &self.elasticsearch_api_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field("elasticsearch_user", &self.elasticsearch_user)
            .field(
                "elasticsearch_password",
                &self.elasticsearch_password.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "opensearch_url",
                &crate::proxy::redact_url_credentials(&self.opensearch_url),
            )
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

impl SearchConfig {
    pub fn from_env() -> Self {
        Self::from_source(&EnvSource::Process)
    }

    pub(super) fn from_source(src: &EnvSource<'_>) -> Self {
        Self {
            driver: src.or("SEARCH_DRIVER", DEFAULT_SEARCH_DRIVER),
            meilisearch_host: src
                .var("MEILISEARCH_HOST")
                .or_else(|| src.var("MEILISEARCH_URL"))
                .unwrap_or_else(|| DEFAULT_MEILISEARCH_HOST.to_string()),
            meilisearch_api_key: src
                .var_non_empty("MEILISEARCH_KEY")
                .or_else(|| src.var_non_empty("MEILISEARCH_API_KEY")),
            elasticsearch_url: src
                .var("ELASTICSEARCH_URL")
                .or_else(|| src.var("ELASTICSEARCH_HOST"))
                .unwrap_or_else(|| DEFAULT_ELASTICSEARCH_URL.to_string()),
            elasticsearch_api_key: src.var_non_empty("ELASTICSEARCH_API_KEY"),
            elasticsearch_user: src.var_non_empty("ELASTICSEARCH_USER"),
            elasticsearch_password: src.var_non_empty("ELASTICSEARCH_PASSWORD"),
            opensearch_url: src
                .var("OPENSEARCH_URL")
                .or_else(|| src.var("OPENSEARCH_HOST"))
                .unwrap_or_else(|| DEFAULT_OPENSEARCH_URL.to_string()),
            opensearch_api_key: src.var_non_empty("OPENSEARCH_API_KEY"),
            opensearch_user: src.var_non_empty("OPENSEARCH_USER"),
            opensearch_password: src
                .var_non_empty("OPENSEARCH_PASSWORD")
                .or_else(|| src.var_non_empty("OPENSEARCH_INITIAL_ADMIN_PASSWORD")),
            opensearch_tls_insecure: src.var("OPENSEARCH_TLS_INSECURE").is_some_and(|v| {
                matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
            }),
        }
    }
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self::from_source(&EnvSource::Empty)
    }
}
