use std::net::SocketAddr;

use serde::{Deserialize, Serialize};

use super::defaults::*;
use super::{Env, EnvSource};
use crate::error::{Result, SyathirError};

/// Configuration options for `ServerConfig` in server.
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
    pub fn from_env() -> Self {
        Self::from_source(&EnvSource::Process, false).unwrap_or_default()
    }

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
        self.debug && !self.env.is_production_like()
    }

    pub(super) fn from_source(src: &EnvSource<'_>, strict: bool) -> Result<Self> {
        let env = src.var("APP_ENV").map_or(Env::Local, |v| Env::parse(&v));
        let trusted_proxies = src
            .var("TRUSTED_PROXIES")
            .or_else(|| src.var("APP_TRUSTED_PROXIES"))
            .map(|raw| super::split_csv(&raw))
            .filter(|list| !list.is_empty())
            .unwrap_or_else(crate::proxy::default_trusted_proxies);
        Ok(Self {
            name: src.or("APP_NAME", DEFAULT_APP_NAME),
            env,
            debug: if env.is_production_like() {
                false
            } else {
                src.bool("APP_DEBUG", true)
            },
            host: src.or("APP_HOST", DEFAULT_HOST),
            port: src.parse_mode("APP_PORT", DEFAULT_PORT, strict)?,
            log_level: src.or("LOG_LEVEL", DEFAULT_LOG_LEVEL),
            trusted_proxies,
        })
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self::from_source(&EnvSource::Empty, false).unwrap_or_else(|_| unreachable!())
    }
}

/// Configuration options for `LimiterConfig` in server.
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

impl LimiterConfig {
    pub fn from_env() -> Self {
        Self::from_source(&EnvSource::Process, false).unwrap_or_default()
    }

    pub(super) fn from_source(src: &EnvSource<'_>, strict: bool) -> Result<Self> {
        let max = if src.var("LIMITER_MAX").is_some() {
            src.parse_mode("LIMITER_MAX", DEFAULT_RATE_LIMIT_MAX, strict)?
        } else {
            src.parse_mode("RATE_LIMIT_MAX", DEFAULT_RATE_LIMIT_MAX, strict)?
        };
        let window_secs = if src.var("LIMITER_WINDOW_SECS").is_some() {
            src.parse_mode(
                "LIMITER_WINDOW_SECS",
                DEFAULT_RATE_LIMIT_WINDOW_SECS,
                strict,
            )?
        } else {
            src.parse_mode(
                "RATE_LIMIT_WINDOW_SECS",
                DEFAULT_RATE_LIMIT_WINDOW_SECS,
                strict,
            )?
        };
        let key_by = src
            .var_non_empty("LIMITER_KEY")
            .or_else(|| src.var_non_empty("RATE_LIMIT_KEY"))
            .unwrap_or_else(default_limiter_key_by);
        Ok(Self {
            max,
            window_secs,
            key_by,
        })
    }
}

impl Default for LimiterConfig {
    fn default() -> Self {
        Self::from_source(&EnvSource::Empty, false).unwrap_or_else(|_| unreachable!())
    }
}

/// Configuration options for `CorsConfig` in server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorsConfig {
    pub allowed_origins: Vec<String>,
    pub allowed_methods: Vec<String>,
    pub allowed_headers: Vec<String>,
    pub allow_credentials: bool,
}

impl Default for CorsConfig {
    fn default() -> Self {
        Self::from_source(&EnvSource::Empty)
    }
}

impl CorsConfig {
    pub fn from_env() -> Self {
        Self::from_source(&EnvSource::Process)
    }

    pub(super) fn from_source(src: &EnvSource<'_>) -> Self {
        Self {
            allowed_origins: src
                .var("CORS_ALLOWED_ORIGINS")
                .map(|s| super::split_csv(&s))
                .unwrap_or_default(),
            allowed_methods: src.var("CORS_ALLOWED_METHODS").map_or_else(
                || super::split_csv(DEFAULT_CORS_ALLOWED_METHODS),
                |s| super::split_csv(&s),
            ),
            allowed_headers: src
                .var("CORS_ALLOWED_HEADERS")
                .map(|s| super::split_csv(&s))
                .unwrap_or_default(),
            allow_credentials: src.bool("CORS_ALLOW_CREDENTIALS", true),
        }
    }
}

/// Configuration options for `SecurityConfig` in server.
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
    pub fn from_env() -> Self {
        Self::from_source(&EnvSource::Process, false).unwrap_or_default()
    }

    pub fn with_csp(mut self, csp: impl Into<String>) -> Self {
        self.csp = Some(csp.into());
        self
    }

    pub(super) fn from_source(src: &EnvSource<'_>, strict: bool) -> Result<Self> {
        Ok(Self {
            body_limit_bytes: src.parse_mode(
                "APP_BODY_LIMIT_BYTES",
                DEFAULT_BODY_LIMIT_BYTES,
                strict,
            )?,
            hsts_max_age_secs: src.parse_mode(
                "SECURITY_HSTS_MAX_AGE",
                DEFAULT_HSTS_MAX_AGE_SECS,
                strict,
            )?,
            hsts_include_subdomains: src.bool("SECURITY_HSTS_SUBDOMAINS", true),
            frame_options: src.or("SECURITY_FRAME_OPTIONS", DEFAULT_FRAME_OPTIONS),
            referrer_policy: src.or("SECURITY_REFERRER_POLICY", DEFAULT_REFERRER_POLICY),
            permissions_policy: src.or("SECURITY_PERMISSIONS_POLICY", DEFAULT_PERMISSIONS_POLICY),
            coop: src.optional_with_default("SECURITY_COOP", DEFAULT_COOP),
            coep: src.var_non_empty("SECURITY_COEP"),
            corp: src.optional_with_default("SECURITY_CORP", DEFAULT_CORP),
            alt_svc: src.optional_with_default("SECURITY_ALT_SVC", DEFAULT_ALT_SVC),
            csp: match src.var("SECURITY_CSP") {
                Some(v) => {
                    let t = v.trim();
                    if t.is_empty() || t.eq_ignore_ascii_case("off") {
                        Some(String::new())
                    } else {
                        Some(t.to_string())
                    }
                }
                None => None,
            },
        })
    }
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self::from_source(&EnvSource::Empty, false).unwrap_or_else(|_| unreachable!())
    }
}
