//! Limiter builder and configuration.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::Request;
use syathir_core::Result;

use crate::driver::{LimiterDriver, RateLimitStatus};
use crate::drivers::MemoryLimiter;

/// Default fallback client identifier if IP extraction cannot determine peer.
pub const DEFAULT_FALLBACK_CLIENT_KEY: &str = "unknown_client";
/// Alias for `DEFAULT_FALLBACK_CLIENT_KEY`.
pub const UNKNOWN_CLIENT_ID: &str = DEFAULT_FALLBACK_CLIENT_KEY;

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
}

impl Limiter {
    /// Create a new limiter with in-memory storage, limit and duration.
    pub fn new(limit: u64, window: Duration) -> Self {
        Self {
            driver: Arc::new(MemoryLimiter::new()),
            limit,
            window,
            key_extractor: Arc::new(default_ip_extractor),
        }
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

    /// Key by client IP address (from X-Forwarded-For, X-Real-IP, or local).
    pub fn by_ip(mut self) -> Self {
        self.key_extractor = Arc::new(default_ip_extractor);
        self
    }

    /// Key by specific request header (e.g. `X-API-Key` or `Authorization`).
    pub fn by_header(mut self, header_name: &'static str) -> Self {
        self.key_extractor = Arc::new(move |req: &Request| {
            req.headers()
                .get(header_name)
                .and_then(|val| val.to_str().ok())
                .unwrap_or("anonymous")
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
}

fn default_ip_extractor(req: &Request) -> String {
    if let Some(forwarded) = req.headers().get("x-forwarded-for") {
        if let Ok(s) = forwarded.to_str() {
            if let Some(first_ip) = s.split(',').next() {
                let trimmed = first_ip.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
    }
    if let Some(real_ip) = req.headers().get("x-real-ip") {
        if let Ok(s) = real_ip.to_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    req.extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip().to_string())
        .unwrap_or_else(|| DEFAULT_FALLBACK_CLIENT_KEY.to_string())
}
