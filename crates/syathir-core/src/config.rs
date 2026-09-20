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
            app_name: "Syathir".into(),
            env: Env::Local,
            debug: true,
            host: "127.0.0.1".into(),
            port: 8000,
            log_level: "info,syathir=debug".into(),
            database_url: None,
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
        let mut cfg = Config::default();

        if let Ok(name) = env::var("APP_NAME") {
            cfg.app_name = name;
        }
        if let Ok(v) = env::var("APP_ENV") {
            cfg.env = Env::parse(&v);
        }
        if let Ok(v) = env::var("APP_DEBUG") {
            cfg.debug = parse_bool(&v);
        }
        if let Ok(v) = env::var("APP_HOST") {
            cfg.host = v;
        }
        if let Ok(v) = env::var("APP_PORT") {
            cfg.port = v
                .parse()
                .map_err(|_| SyathirError::Config(format!("invalid APP_PORT: {v}")))?;
        }
        if let Ok(v) = env::var("LOG_LEVEL") {
            cfg.log_level = v;
        }
        if let Ok(v) = env::var("DATABASE_URL") {
            cfg.database_url = Some(v);
        }

        if cfg.env.is_production() {
            cfg.debug = false;
        }

        Ok(cfg)
    }

    pub fn listen_addr(&self) -> SocketAddr {
        let ip: std::net::IpAddr = self
            .host
            .parse()
            .unwrap_or_else(|_| std::net::IpAddr::from([127, 0, 0, 1]));
        SocketAddr::from((ip, self.port))
    }
}

fn parse_bool(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}
