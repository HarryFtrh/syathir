use serde::{Deserialize, Serialize};
use std::time::Duration;

fn serialize_redacted_url<S: serde::Serializer>(
    url: &str,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(&crate::redact_database_url(url))
}

/// Configuration options for `ClickHouseConfig` in config.
#[derive(Clone, Serialize, Deserialize)]
pub struct ClickHouseConfig {
    #[serde(serialize_with = "serialize_redacted_url")]
    pub url: String,
    pub database: String,
    pub user: Option<String>,
    #[serde(default, skip_serializing)]
    pub password: Option<String>,
    pub batch_size: usize,
    pub flush_interval: Duration,
    pub timeout: Duration,
    pub max_retries: u32,
    pub async_insert: bool,
    pub wait_for_async_insert: bool,
}

impl std::fmt::Debug for ClickHouseConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClickHouseConfig")
            .field("url", &crate::redact_database_url(&self.url))
            .field("database", &self.database)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("batch_size", &self.batch_size)
            .field("flush_interval", &self.flush_interval)
            .field("timeout", &self.timeout)
            .field("max_retries", &self.max_retries)
            .field("async_insert", &self.async_insert)
            .field("wait_for_async_insert", &self.wait_for_async_insert)
            .finish()
    }
}

pub const DEFAULT_CLICKHOUSE_URL: &str = "http://localhost:8123";
pub const DEFAULT_CLICKHOUSE_DB: &str = "default";
pub const DEFAULT_CLICKHOUSE_USER: &str = "default";
pub const DEFAULT_CLICKHOUSE_BATCH_SIZE: usize = 1000;
pub const DEFAULT_CLICKHOUSE_FLUSH_INTERVAL: Duration = Duration::from_secs(2);
pub const DEFAULT_CLICKHOUSE_TIMEOUT: Duration = Duration::from_secs(15);
pub const DEFAULT_CLICKHOUSE_MAX_RETRIES: u32 = 3;

impl Default for ClickHouseConfig {
    fn default() -> Self {
        Self::from_env_with_url(
            std::env::var("CLICKHOUSE_URL").unwrap_or_else(|_| DEFAULT_CLICKHOUSE_URL.to_string()),
        )
    }
}

impl ClickHouseConfig {
    fn from_env_with_url(url: String) -> Self {
        let database =
            std::env::var("CLICKHOUSE_DB").unwrap_or_else(|_| DEFAULT_CLICKHOUSE_DB.to_string());
        let user = std::env::var("CLICKHOUSE_USER")
            .ok()
            .or_else(|| Some(DEFAULT_CLICKHOUSE_USER.to_string()));
        let password = std::env::var("CLICKHOUSE_PASSWORD").ok();
        let batch_size =
            syathir_core::env_parse("CLICKHOUSE_BATCH_SIZE", DEFAULT_CLICKHOUSE_BATCH_SIZE)
                .unwrap_or(DEFAULT_CLICKHOUSE_BATCH_SIZE);
        let flush_secs = syathir_core::env_parse(
            "CLICKHOUSE_FLUSH_SECS",
            DEFAULT_CLICKHOUSE_FLUSH_INTERVAL.as_secs(),
        )
        .unwrap_or(DEFAULT_CLICKHOUSE_FLUSH_INTERVAL.as_secs());
        let timeout_secs = syathir_core::env_parse(
            "CLICKHOUSE_TIMEOUT_SECS",
            DEFAULT_CLICKHOUSE_TIMEOUT.as_secs(),
        )
        .unwrap_or(DEFAULT_CLICKHOUSE_TIMEOUT.as_secs());
        let max_retries =
            syathir_core::env_parse("CLICKHOUSE_MAX_RETRIES", DEFAULT_CLICKHOUSE_MAX_RETRIES)
                .unwrap_or(DEFAULT_CLICKHOUSE_MAX_RETRIES);
        let async_insert = syathir_core::env_bool("CLICKHOUSE_ASYNC_INSERT", false);
        let wait_for_async_insert =
            syathir_core::env_bool("CLICKHOUSE_WAIT_FOR_ASYNC_INSERT", true);

        Self {
            url,
            database,
            user,
            password,
            batch_size,
            flush_interval: Duration::from_secs(flush_secs),
            timeout: Duration::from_secs(timeout_secs),
            max_retries,
            async_insert,
            wait_for_async_insert,
        }
    }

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
        Ok(Self::from_env_with_url(url))
    }

    pub fn optional_from_env() -> Option<Self> {
        Self::try_from_env().ok()
    }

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

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn max_retries(mut self, retries: u32) -> Self {
        self.max_retries = retries;
        self
    }

    pub fn async_insert(mut self, enabled: bool, wait: bool) -> Self {
        self.async_insert = enabled;
        self.wait_for_async_insert = wait;
        self
    }

    pub fn flush_interval(mut self, interval: Duration) -> Self {
        self.flush_interval = interval;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_url_and_password_and_serde_skips_password() {
        let cfg = ClickHouseConfig::new("http://admin:super_secret_pw@ch.internal:8123", "logs")
            .with_auth("admin", "another_secret_pw");
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("super_secret_pw"));
        assert!(!dbg.contains("another_secret_pw"));
        assert!(dbg.contains("[REDACTED]"));

        let json = serde_json::to_string(&cfg).unwrap();
        assert!(!json.contains("another_secret_pw"));
        assert!(!json.contains("\"password\""));
    }
}
