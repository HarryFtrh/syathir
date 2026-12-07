//! In-memory sliding window Rate Limiting middleware.
//!
//! Protects endpoints against brute-force attacks and volumetric flood.
//! Sets standard `X-RateLimit-Limit`, `X-RateLimit-Remaining`, and `Retry-After` headers.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::sync::Mutex;

#[derive(Debug, Clone)]
pub struct RateLimiterConfig {
    /// Maximum number of requests allowed within the window duration.
    pub max_requests: u32,
    /// Duration of the sliding rate-limit window.
    pub window: Duration,
    /// Whether to trust `X-Forwarded-For` and `X-Real-IP` headers.
    /// Default is `false` to prevent client IP spoofing attacks when directly exposed.
    /// Set to `true` when explicitly deployed behind a trusted reverse proxy (Caddy, K8s Ingress).
    pub trust_forwarded_headers: bool,
    /// Fallback identifier when peer IP or proxy header is unavailable.
    pub fallback_key: String,
}

pub const DEFAULT_RATE_LIMIT_MAX: u32 = syathir_core::config::DEFAULT_RATE_LIMIT_MAX;
pub const DEFAULT_RATE_LIMIT_WINDOW_SECS: u64 =
    syathir_core::config::DEFAULT_RATE_LIMIT_WINDOW_SECS;
pub const DEFAULT_RATE_LIMIT_FALLBACK_KEY: &str =
    syathir_core::config::DEFAULT_RATE_LIMIT_FALLBACK_KEY;

impl Default for RateLimiterConfig {
    fn default() -> Self {
        let max_requests =
            syathir_core::env_parse("RATE_LIMIT_MAX", DEFAULT_RATE_LIMIT_MAX)
                .unwrap_or(DEFAULT_RATE_LIMIT_MAX);
        let window_secs = syathir_core::env_parse(
            "RATE_LIMIT_WINDOW_SECS",
            DEFAULT_RATE_LIMIT_WINDOW_SECS,
        )
        .unwrap_or(DEFAULT_RATE_LIMIT_WINDOW_SECS);
        let trust_proxy = syathir_core::env_bool("TRUST_PROXY_HEADERS", false);
        Self {
            max_requests,
            window: Duration::from_secs(window_secs),
            trust_forwarded_headers: trust_proxy,
            fallback_key: syathir_core::env_or(
                "RATE_LIMIT_FALLBACK_KEY",
                DEFAULT_RATE_LIMIT_FALLBACK_KEY,
            ),
        }
    }
}

#[derive(Debug, Clone)]
struct ClientBucket {
    count: u32,
    window_start: Instant,
}

#[derive(Debug, Clone)]
pub struct RateLimitDecision {
    pub allowed: bool,
    pub limit: u32,
    pub remaining: u32,
    pub retry_after_secs: u64,
}

/// Thread-safe in-memory rate limiter.
#[derive(Clone)]
pub struct RateLimiter {
    config: RateLimiterConfig,
    buckets: Arc<Mutex<HashMap<String, ClientBucket>>>,
}

impl RateLimiter {
    pub fn new(max_requests: u32, window: Duration) -> Self {
        Self {
            config: RateLimiterConfig {
                max_requests,
                window,
                trust_forwarded_headers: false,
                fallback_key: DEFAULT_RATE_LIMIT_FALLBACK_KEY.to_string(),
            },
            buckets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_config(config: RateLimiterConfig) -> Self {
        Self {
            config,
            buckets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Check if a request for `key` is permitted under the current rate limit.
    pub async fn check(&self, key: &str) -> RateLimitDecision {
        let mut map = self.buckets.lock().await;
        let now = Instant::now();

        // Prevent memory leak by pruning expired keys when map grows large
        if map.len() > 5000 {
            let window = self.config.window;
            map.retain(|_, b| now.duration_since(b.window_start) < window);
            if map.len() > 10_000 {
                let max_req = self.config.max_requests;
                // Identify candidates to evict: prioritize oldest entries that haven't exceeded quota
                let mut candidates: Vec<(String, Instant, bool)> = map
                    .iter()
                    .map(|(k, b)| (k.clone(), b.window_start, b.count >= max_req))
                    .collect();
                // Sort so non-exceeded entries and oldest window_start come first
                candidates.sort_by(|a, b| match (a.2, b.2) {
                    (false, true) => std::cmp::Ordering::Less,
                    (true, false) => std::cmp::Ordering::Greater,
                    _ => a.1.cmp(&b.1),
                });
                let evict_count = map.len().saturating_sub(8_000);
                for (k, _, _) in candidates.into_iter().take(evict_count) {
                    map.remove(&k);
                }
            }
        }

        let bucket = map.entry(key.to_string()).or_insert_with(|| ClientBucket {
            count: 0,
            window_start: now,
        });

        let elapsed = now.duration_since(bucket.window_start);

        if elapsed >= self.config.window {
            bucket.count = 1;
            bucket.window_start = now;
            RateLimitDecision {
                allowed: true,
                limit: self.config.max_requests,
                remaining: self.config.max_requests.saturating_sub(1),
                retry_after_secs: 0,
            }
        } else if bucket.count < self.config.max_requests {
            bucket.count += 1;
            RateLimitDecision {
                allowed: true,
                limit: self.config.max_requests,
                remaining: self.config.max_requests.saturating_sub(bucket.count),
                retry_after_secs: 0,
            }
        } else {
            let retry_after = self.config.window.saturating_sub(elapsed).as_secs().max(1);
            RateLimitDecision {
                allowed: false,
                limit: self.config.max_requests,
                remaining: 0,
                retry_after_secs: retry_after,
            }
        }
    }

    /// Helper to resolve client key from request headers (`X-Forwarded-For`, `X-Real-IP`, or fallback).
    pub fn extract_client_key(req: &Request) -> String {
        Self::extract_client_key_with_fallback(req, DEFAULT_RATE_LIMIT_FALLBACK_KEY)
    }

    pub fn extract_client_key_with_fallback(req: &Request, fallback: &str) -> String {
        let peer_ip = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0.ip());

        let trusted_proxies = req
            .extensions()
            .get::<std::sync::Arc<syathir_core::AppState>>()
            .map(|s| s.config.trusted_proxies.as_slice())
            .unwrap_or(&[]);

        let forwarded = req
            .headers()
            .get("forwarded")
            .and_then(|v| v.to_str().ok());
        let xff = req
            .headers()
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok());
        let x_real = req
            .headers()
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok());

        syathir_core::extract_client_ip_from_headers(
            peer_ip,
            forwarded,
            xff,
            x_real,
            trusted_proxies,
            fallback,
        )
    }

    /// Resolve client key for rate-limiting, honoring trust_forwarded_headers and trusted proxies.
    pub fn resolve_key(&self, req: &Request) -> String {
        let peer_ip = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0.ip());

        if self.config.trust_forwarded_headers {
            let trusted_proxies = req
                .extensions()
                .get::<std::sync::Arc<syathir_core::AppState>>()
                .map(|s| s.config.trusted_proxies.as_slice())
                .unwrap_or(&[]);

            let forwarded = req
                .headers()
                .get("forwarded")
                .and_then(|v| v.to_str().ok());
            let xff = req
                .headers()
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok());
            let x_real = req
                .headers()
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok());

            syathir_core::extract_client_ip_from_headers(
                peer_ip,
                forwarded,
                xff,
                x_real,
                trusted_proxies,
                &self.config.fallback_key,
            )
        } else {
            // When proxy headers are explicitly untrusted, fall back strictly to peer socket address
            peer_ip
                .map(|ip| ip.to_string())
                .unwrap_or_else(|| self.config.fallback_key.clone())
        }
    }
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::with_config(RateLimiterConfig::default())
    }
}

impl<S> FromRequestParts<S> for RateLimiter
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        Ok(parts
            .extensions
            .get::<RateLimiter>()
            .cloned()
            .unwrap_or_default())
    }
}

/// Axum middleware function for enforcing rate limits.
pub async fn rate_limit_middleware(req: Request, next: Next) -> Response {
    let limiter = req
        .extensions()
        .get::<RateLimiter>()
        .cloned()
        .unwrap_or_default();
    let key = limiter.resolve_key(&req);
    let decision = limiter.check(&key).await;

    if !decision.allowed {
        let problem = crate::problem::ProblemDetails::too_many_requests(format!(
            "Too many requests. Please retry after {}s.",
            decision.retry_after_secs
        ))
        .extension("retry_after_secs", decision.retry_after_secs);

        let mut resp = problem.into_response();
        let headers = resp.headers_mut();

        if let Ok(val) = HeaderValue::from_str(&decision.retry_after_secs.to_string()) {
            headers.insert(HeaderName::from_static("retry-after"), val.clone());
            // Standard IETF RateLimit-Reset
            headers.insert(HeaderName::from_static("ratelimit-reset"), val);
        }
        if let Ok(val) = HeaderValue::from_str(&decision.limit.to_string()) {
            // IETF and legacy headers
            headers.insert(HeaderName::from_static("ratelimit-limit"), val.clone());
            headers.insert(HeaderName::from_static("x-ratelimit-limit"), val);
        }
        headers.insert(
            HeaderName::from_static("ratelimit-remaining"),
            HeaderValue::from_static("0"),
        );
        headers.insert(
            HeaderName::from_static("x-ratelimit-remaining"),
            HeaderValue::from_static("0"),
        );

        return resp;
    }

    let mut response = next.run(req).await;
    let headers = response.headers_mut();

    if let Ok(val) = HeaderValue::from_str(&decision.limit.to_string()) {
        headers.insert(HeaderName::from_static("ratelimit-limit"), val.clone());
        headers.insert(HeaderName::from_static("x-ratelimit-limit"), val);
    }
    if let Ok(val) = HeaderValue::from_str(&decision.remaining.to_string()) {
        headers.insert(HeaderName::from_static("ratelimit-remaining"), val.clone());
        headers.insert(HeaderName::from_static("x-ratelimit-remaining"), val);
    }

    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_rate_limiter_allows_and_throttles() {
        let limiter = RateLimiter::new(2, Duration::from_millis(100));

        let d1 = limiter.check("client_a").await;
        assert!(d1.allowed);
        assert_eq!(d1.remaining, 1);

        let d2 = limiter.check("client_a").await;
        assert!(d2.allowed);
        assert_eq!(d2.remaining, 0);

        let d3 = limiter.check("client_a").await;
        assert!(!d3.allowed);
        assert_eq!(d3.remaining, 0);
        assert!(d3.retry_after_secs >= 1);

        // Different client is not blocked
        let d_b = limiter.check("client_b").await;
        assert!(d_b.allowed);

        // Wait for window reset
        tokio::time::sleep(Duration::from_millis(120)).await;
        let d4 = limiter.check("client_a").await;
        assert!(d4.allowed);
    }
}
