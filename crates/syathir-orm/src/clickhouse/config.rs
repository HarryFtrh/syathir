//! ClickHouse connection and ingestion configuration.

use std::time::Duration;
use serde::{Deserialize, Serialize};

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

impl Default for ClickHouseConfig {
    fn default() -> Self {
        Self {
            url: "http://localhost:8123".to_string(),
            database: "default".to_string(),
            user: Some("default".to_string()),
            password: None,
            batch_size: 1000,
            flush_interval: Duration::from_secs(2),
        }
    }
}

impl ClickHouseConfig {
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
