//! Limiter builder and configuration.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::Request;
use syathir_core::Result;

use crate::driver::{LimiterDriver, RateLimitStatus};
use crate::drivers::MemoryLimiter;

/// Default fallback client identifier if IP extraction cannot determine peer.
pub const DEFAULT_FALLBACK_CLIENT_KEY: &str =
    syathir_core::config::DEFAULT_RATE_LIMIT_FALLBACK_KEY;
/// Alias for `DEFAULT_FALLBACK_CLIENT_KEY`.
pub const UNKNOWN_CLIENT_ID: &str = DEFAULT_FALLBACK_CLIENT_KEY;
/// Default fallback header client identifier when header is missing or empty.
pub const DEFAULT_FALLBACK_HEADER_KEY: &str = "anonymous";

/// Default window intervals.
pub const WINDOW_PER_SECOND: Duration = Duration::from_secs(1);
pub const WINDOW_PER_MINUTE: Duration = Duration::from_secs(60);
pub const WINDOW_PER_HOUR: Duration = Duration::from_secs(3600);

pub const PER_SECOND: Duration = WINDOW_PER_SECOND;
pub const PER_MINUTE: Duration = WINDOW_PER_MINUTE;
pub const PER_HOUR: Duration = WINDOW_PER_HOUR;

pub type KeyExtractor = Arc<dyn Fn(&Request) -> String + Send + Sync>;

/// Ergonomic rate limiter configurator and coordinator.
#[derive(Clone)]
pub struct Limiter {
    pub(crate) driver: Arc<dyn LimiterDriver>,
    pub(crate) limit: u64,
    pub(crate) window: Duration,
    pub(crate) key_extractor: KeyExtractor,
    pub(crate) trusted_proxies: Vec<String>,
}

impl Limiter {
    /// Create a new limiter with in-memory storage, limit and duration.
    pub fn new(limit: u64, window: Duration) -> Self {
        let trusted = syathir_core::default_trusted_proxies();
        Self {
            driver: Arc::new(MemoryLimiter::new()),
            limit,
            window,
            key_extractor: make_ip_extractor(trusted.clone()),
            trusted_proxies: trusted,
        }
    }

    /// Create a limiter from typed [`syathir_core::config::LimiterConfig`].
    pub fn from_config(config: &syathir_core::config::LimiterConfig) -> Self {
        Self::new(
            config.max as u64,
            Duration::from_secs(config.window_secs),
        )
    }

    /// Rate limit per second.
    pub fn per_second(limit: u64) -> Self {
        Self::new(limit, WINDOW_PER_SECOND)
    }

    /// Rate limit per minute.
    pub fn per_minute(limit: u64) -> Self {
        Self::new(limit, WINDOW_PER_MINUTE)
    }

    /// Rate limit per hour.
    pub fn per_hour(limit: u64) -> Self {
        Self::new(limit, WINDOW_PER_HOUR)
    }

    /// Switch underlying driver (e.g. to Redis).
    pub fn with_driver(mut self, driver: Arc<dyn LimiterDriver>) -> Self {
        self.driver = driver;
        self
    }

    /// Configure list of trusted proxy CIDRs/IPs for secure client IP extraction.
    pub fn with_trusted_proxies(mut self, proxies: Vec<String>) -> Self {
        self.trusted_proxies = proxies.clone();
        self.key_extractor = make_ip_extractor(proxies);
        self
    }

    /// Key by client IP address (verified through trusted proxies).
    pub fn by_ip(mut self) -> Self {
        self.key_extractor = make_ip_extractor(self.trusted_proxies.clone());
        self
    }

    /// Key by specific request header (e.g. `X-API-Key` or `Authorization`).
    pub fn by_header(mut self, header_name: &'static str) -> Self {
        self.key_extractor = Arc::new(move |req: &Request| {
            req.headers()
                .get(header_name)
                .and_then(|val| val.to_str().ok())
                .unwrap_or(DEFAULT_FALLBACK_HEADER_KEY)
                .to_string()
        });
        self
    }

    /// Key by custom closure.
    pub fn by_key<F>(mut self, extractor: F) -> Self
    where
        F: Fn(&Request) -> String + Send + Sync + 'static,
    {
        self.key_extractor = Arc::new(extractor);
        self
    }

    /// Evaluate quota manually for an explicit key.
    pub async fn check(&self, key: &str) -> Result<RateLimitStatus> {
        self.driver.hit(key, self.limit, self.window).await
    }

    /// Reset quota manually for an explicit key.
    pub async fn reset(&self, key: &str) -> Result<()> {
        self.driver.reset(key).await
    }

    /// Clear quota manually for an explicit key (alias for `reset`).
    pub async fn clear(&self, key: &str) -> Result<()> {
        self.reset(key).await
    }
}

/// Construct an IP extractor closure that validates reverse proxies before trusting forwarding headers.
pub fn make_ip_extractor(trusted_proxies: Vec<String>) -> KeyExtractor {
    Arc::new(move |req: &Request| {
        let peer_ip = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0.ip())
            .or_else(|| {
                let trust_headers = std::env::var("TRUST_PROXY_HEADERS")
                    .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
                    .unwrap_or(false);
                if trust_headers {
                    Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
                } else {
                    None
                }
            });

        let forwarded = req
            .headers()
            .get("forwarded")
            .and_then(|val| val.to_str().ok());

        let x_forwarded_for = req
            .headers()
            .get("x-forwarded-for")
            .and_then(|val| val.to_str().ok());

        let x_real_ip = req
            .headers()
            .get("x-real-ip")
            .and_then(|val| val.to_str().ok());

        syathir_core::extract_client_ip_from_headers(
            peer_ip,
            forwarded,
            x_forwarded_for,
            x_real_ip,
            &trusted_proxies,
            DEFAULT_FALLBACK_CLIENT_KEY,
        )
    })
}

/// A rate limiting tier defining the client identification key, quota limit, and window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RateLimitTier {
    pub key: String,
    pub limit: u64,
    pub window: Duration,
}

impl RateLimitTier {
    pub fn new(key: impl Into<String>, limit: u64, window: Duration) -> Self {
        Self {
            key: key.into(),
            limit,
            window,
        }
    }

    pub fn per_second(key: impl Into<String>, limit: u64) -> Self {
        Self::new(key, limit, WINDOW_PER_SECOND)
    }

    pub fn per_minute(key: impl Into<String>, limit: u64) -> Self {
        Self::new(key, limit, WINDOW_PER_MINUTE)
    }

    pub fn per_hour(key: impl Into<String>, limit: u64) -> Self {
        Self::new(key, limit, WINDOW_PER_HOUR)
    }
}

pub type TierResolver = Arc<dyn Fn(&Request) -> RateLimitTier + Send + Sync>;

/// Multi-tier dynamic rate limiter (e.g. guests vs authenticated users vs premium API tiers).
#[derive(Clone)]
pub struct TieredLimiter {
    pub(crate) driver: Arc<dyn LimiterDriver>,
    pub(crate) resolver: TierResolver,
}

impl TieredLimiter {
    pub fn new<F>(resolver: F) -> Self
    where
        F: Fn(&Request) -> RateLimitTier + Send + Sync + 'static,
    {
        Self {
            driver: Arc::new(MemoryLimiter::new()),
            resolver: Arc::new(resolver),
        }
    }

    pub fn with_driver(mut self, driver: Arc<dyn LimiterDriver>) -> Self {
        self.driver = driver;
        self
    }

    pub async fn check(&self, tier: &RateLimitTier) -> Result<RateLimitStatus> {
        self.driver.hit(&tier.key, tier.limit, tier.window).await
    }

    pub async fn reset(&self, key: &str) -> Result<()> {
        self.driver.reset(key).await
    }
}
