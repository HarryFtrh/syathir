//! ClickHouse connection and ingestion configuration.

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// ClickHouse client and batch ingestion configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClickHouseConfig {
    /// HTTP endpoint URL (e.g. `"http://localhost:8123"`).
    pub url: String,
    /// Target ClickHouse database name.
    pub database: String,
    /// Authentication username (default: `"default"`).
    pub user: Option<String>,
    /// Authentication password.
    pub password: Option<String>,
    /// Maximum rows to buffer before flushing to ClickHouse (default: 1000).
    pub batch_size: usize,
    /// Maximum duration before flushing partial batches (default: 2s).
    pub flush_interval: Duration,
}

pub const DEFAULT_CLICKHOUSE_URL: &str = "http://localhost:8123";
pub const DEFAULT_CLICKHOUSE_DB: &str = "default";
pub const DEFAULT_CLICKHOUSE_USER: &str = "default";
pub const DEFAULT_CLICKHOUSE_BATCH_SIZE: usize = 1000;
pub const DEFAULT_CLICKHOUSE_FLUSH_INTERVAL: Duration = Duration::from_secs(2);

impl Default for ClickHouseConfig {
    fn default() -> Self {
        let url =
            std::env::var("CLICKHOUSE_URL").unwrap_or_else(|_| DEFAULT_CLICKHOUSE_URL.to_string());
        let database =
            std::env::var("CLICKHOUSE_DB").unwrap_or_else(|_| DEFAULT_CLICKHOUSE_DB.to_string());
        let user = std::env::var("CLICKHOUSE_USER")
            .ok()
            .or_else(|| Some(DEFAULT_CLICKHOUSE_USER.to_string()));
        let password = std::env::var("CLICKHOUSE_PASSWORD").ok();
        Self {
            url,
            database,
            user,
            password,
            batch_size: DEFAULT_CLICKHOUSE_BATCH_SIZE,
            flush_interval: DEFAULT_CLICKHOUSE_FLUSH_INTERVAL,
        }
    }
}

impl ClickHouseConfig {
    /// Load ClickHouse configuration from environment variables with fail-fast validation.
    /// Returns error if CLICKHOUSE_URL is missing or empty.
    pub fn try_from_env() -> syathir_core::Result<Self> {
        let url = std::env::var("CLICKHOUSE_URL").map_err(|_| {
            syathir_core::SyathirError::Config(
                "CLICKHOUSE_URL environment variable is required".into(),
            )
        })?;
        if url.trim().is_empty() {
            return Err(syathir_core::SyathirError::Config(
                "CLICKHOUSE_URL cannot be empty".into(),
            ));
        }
        let database =
            std::env::var("CLICKHOUSE_DB").unwrap_or_else(|_| DEFAULT_CLICKHOUSE_DB.to_string());
        let user = std::env::var("CLICKHOUSE_USER")
            .ok()
            .or_else(|| Some(DEFAULT_CLICKHOUSE_USER.to_string()));
        let password = std::env::var("CLICKHOUSE_PASSWORD").ok();
        let batch_size =
            syathir_core::env_parse("CLICKHOUSE_BATCH_SIZE", DEFAULT_CLICKHOUSE_BATCH_SIZE)
                .unwrap_or(DEFAULT_CLICKHOUSE_BATCH_SIZE);
        let flush_secs = syathir_core::env_parse("CLICKHOUSE_FLUSH_SECS", 2).unwrap_or(2);

        Ok(Self {
            url,
            database,
            user,
            password,
            batch_size,
            flush_interval: Duration::from_secs(flush_secs),
        })
    }

    /// Load ClickHouse configuration from environment variables with fail-fast validation.
    /// Returns error if `CLICKHOUSE_URL` is missing or empty.
    pub fn from_env() -> syathir_core::Result<Self> {
        Self::try_from_env()
    }

    pub fn new(url: impl Into<String>, database: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            database: database.into(),
            ..Default::default()
        }
    }

    pub fn with_auth(mut self, user: impl Into<String>, password: impl Into<String>) -> Self {
        self.user = Some(user.into());
        self.password = Some(password.into());
        self
    }

    pub fn batch_size(mut self, size: usize) -> Self {
        self.batch_size = size;
        self
    }

    pub fn flush_interval(mut self, interval: Duration) -> Self {
        self.flush_interval = interval;
        self
    }
}
