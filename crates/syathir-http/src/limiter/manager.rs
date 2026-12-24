use std::sync::Arc;
use std::time::Duration;

use axum::extract::Request;
use syathir_core::{IsolationScopes, Result};

use crate::limiter::driver::{LimiterDriver, RateLimitStatus};
use crate::limiter::drivers::MemoryLimiter;

pub const DEFAULT_FALLBACK_CLIENT_KEY: &str = syathir_core::config::DEFAULT_RATE_LIMIT_FALLBACK_KEY;

pub const DEFAULT_FALLBACK_HEADER_KEY: &str = "anonymous";

pub const WINDOW_PER_SECOND: Duration = Duration::from_secs(1);
pub const WINDOW_PER_MINUTE: Duration = Duration::from_secs(60);
pub const WINDOW_PER_HOUR: Duration = Duration::from_secs(3600);

pub type KeyExtractor = Arc<dyn Fn(&Request) -> String + Send + Sync>;

#[derive(Clone)]
pub struct Limiter {
    pub(crate) driver: Arc<dyn LimiterDriver>,
    pub(crate) limit: u64,
    pub(crate) window: Duration,
    pub(crate) key_extractor: KeyExtractor,
    pub(crate) trusted_proxies: Vec<String>,
}

impl Limiter {
    pub fn new(limit: u64, window: Duration) -> Self {
        let trusted = syathir_core::default_trusted_proxies();
        Self {
            driver: Arc::new(MemoryLimiter::new()),
            limit,
            window,
            key_extractor: make_identity_extractor(),
            trusted_proxies: trusted,
        }
    }

    pub fn from_config(config: &syathir_core::config::LimiterConfig) -> Self {
        let limiter = Self::new(config.max as u64, Duration::from_secs(config.window_secs));
        limiter.with_key_strategy(&config.key_by)
    }

    pub fn per_second(limit: u64) -> Self {
        Self::new(limit, WINDOW_PER_SECOND)
    }

    pub fn per_minute(limit: u64) -> Self {
        Self::new(limit, WINDOW_PER_MINUTE)
    }

    pub fn per_hour(limit: u64) -> Self {
        Self::new(limit, WINDOW_PER_HOUR)
    }

    pub fn with_driver(mut self, driver: Arc<dyn LimiterDriver>) -> Self {
        self.driver = driver;
        self
    }

    pub fn with_trusted_proxies(mut self, proxies: Vec<String>) -> Self {
        self.trusted_proxies = proxies;
        self
    }

    /// Key strictly by authenticated credential / session / API key / isolation scope, without using IP.
    pub fn by_identity(mut self) -> Self {
        self.key_extractor = make_identity_extractor();
        self
    }

    /// Opt-in: key by identity first, falling back to client IP only for anonymous requests.
    pub fn by_identity_or_ip(mut self) -> Self {
        let ip_fallback = make_ip_extractor(self.trusted_proxies.clone());
        self.key_extractor = make_identity_or_fallback_extractor(ip_fallback);
        self
    }

    /// Key by verified identity, falling back to client IP for unauthenticated callers
    /// so rotating arbitrary unverified session cookies or `Authorization` headers cannot bypass limits.
    pub fn by_session(mut self) -> Self {
        let ip_fallback = make_ip_extractor(self.trusted_proxies.clone());
        self.key_extractor = Arc::new(move |req: &Request| {
            if let Some(verified) = req.extensions().get::<syathir_core::VerifiedIdentity>() {
                if !verified.0.is_empty() {
                    return verified.0.clone();
                }
            }
            format!("unauth:{}", (ip_fallback)(req))
        });
        self
    }

    /// Key by verified identity, falling back to client IP for unauthenticated callers
    /// so rotating arbitrary unverified API key or `Authorization` headers cannot bypass limits.
    pub fn by_api_key(mut self) -> Self {
        let ip_fallback = make_ip_extractor(self.trusted_proxies.clone());
        self.key_extractor = Arc::new(move |req: &Request| {
            if let Some(verified) = req.extensions().get::<syathir_core::VerifiedIdentity>() {
                if !verified.0.is_empty() {
                    return verified.0.clone();
                }
            }
            format!("unauth:{}", (ip_fallback)(req))
        });
        self
    }

    /// Key by resolved tenant / isolation scopes extension (no IP).
    pub fn by_tenant(mut self) -> Self {
        self.key_extractor = Arc::new(|req: &Request| {
            extract_scope_key(req).unwrap_or_else(|| DEFAULT_FALLBACK_HEADER_KEY.to_string())
        });
        self
    }

    pub fn by_ip(mut self) -> Self {
        self.key_extractor = make_ip_extractor(self.trusted_proxies.clone());
        self
    }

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

    pub fn by_key<F>(mut self, extractor: F) -> Self
    where
        F: Fn(&Request) -> String + Send + Sync + 'static,
    {
        self.key_extractor = Arc::new(extractor);
        self
    }

    /// Select key extraction strategy by config name (`identity`, `identity_or_ip`, `session`, `api_key`, `tenant`, `ip`, `header:<name>`).
    pub fn with_key_strategy(self, strategy: &str) -> Self {
        let trimmed = strategy.trim();
        let lower = trimmed.to_ascii_lowercase();
        if let Some(header_name) = trimmed.strip_prefix("header:") {
            let owned = header_name.trim().to_ascii_lowercase();
            return self.by_key(move |req: &Request| {
                req.headers()
                    .get(owned.as_str())
                    .and_then(|val| val.to_str().ok())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(DEFAULT_FALLBACK_HEADER_KEY)
                    .to_string()
            });
        }
        match lower.as_str() {
            "" | "identity" | "user" | "auto" => self.by_identity(),
            "identity_or_ip" => self.by_identity_or_ip(),
            "session" => self.by_session(),
            "api_key" | "apikey" => self.by_api_key(),
            "tenant" | "scope" => self.by_tenant(),
            "ip" => self.by_ip(),
            _ => self,
        }
    }

    /// Control whether forwarded proxy headers (`Forwarded`, `X-Forwarded-For`, `X-Real-IP`)
    /// are consulted when extracting the anonymous fallback client key.
    pub fn with_forwarded_headers(mut self, trust: bool) -> Self {
        let fallback = DEFAULT_FALLBACK_CLIENT_KEY.to_string();
        let ip_fallback = make_peer_or_forwarded_extractor(trust, fallback);
        self.key_extractor = make_identity_or_fallback_extractor(ip_fallback);
        self
    }

    /// Build a [`Limiter`] defaulting key strategy from `LIMITER_KEY` / `RATE_LIMIT_KEY`
    /// (`identity` by default — never uses IP unless `LIMITER_KEY=ip` or `identity_or_ip`),
    /// and proxy header trust from `TRUST_PROXY_HEADERS` (false by default).
    pub fn from_env_limits(limit: u64, window: Duration) -> Self {
        let trust = syathir_core::env_bool("TRUST_PROXY_HEADERS", false);
        let fallback = syathir_core::env_or("RATE_LIMIT_FALLBACK_KEY", DEFAULT_FALLBACK_CLIENT_KEY);
        let strategy = std::env::var("LIMITER_KEY")
            .or_else(|_| std::env::var("RATE_LIMIT_KEY"))
            .unwrap_or_else(|_| syathir_core::config::DEFAULT_RATE_LIMIT_KEY_BY.to_string());
        let mut limiter = Self::new(limit, window);
        if matches!(
            strategy.trim().to_ascii_lowercase().as_str(),
            "identity_or_ip" | "ip"
        ) {
            let ip_fallback = make_peer_or_forwarded_extractor(trust, fallback);
            limiter.key_extractor = if strategy.trim().eq_ignore_ascii_case("ip") {
                ip_fallback
            } else {
                make_identity_or_fallback_extractor(ip_fallback)
            };
            return limiter;
        }
        limiter.with_key_strategy(&strategy)
    }

    pub async fn check(&self, key: &str) -> Result<RateLimitStatus> {
        self.driver.hit(key, self.limit, self.window).await
    }

    pub async fn reset(&self, key: &str) -> Result<()> {
        self.driver.reset(key).await
    }
}

fn extract_scope_key(req: &Request) -> Option<String> {
    req.extensions()
        .get::<IsolationScopes>()
        .map(IsolationScopes::as_key)
        .filter(|k| !k.is_empty())
        .map(|k| format!("scope:{k}"))
}

fn extract_request_identity_key(req: &Request) -> Option<String> {
    if let Some(verified) = req.extensions().get::<syathir_core::VerifiedIdentity>() {
        if !verified.0.is_empty() {
            return Some(verified.0.clone());
        }
    }
    if let Some(scope) = extract_scope_key(req) {
        return Some(scope);
    }
    // Never trust raw unverified Authorization/API-key/Cookie headers for rate-limit bucketing;
    // unauthenticated requests must fall back to IP/fallback bucketing so random headers cannot bypass limits.
    None
}

fn make_identity_extractor() -> KeyExtractor {
    Arc::new(|req: &Request| {
        extract_request_identity_key(req).unwrap_or_else(|| DEFAULT_FALLBACK_HEADER_KEY.to_string())
    })
}

fn make_identity_or_fallback_extractor(fallback: KeyExtractor) -> KeyExtractor {
    Arc::new(move |req: &Request| {
        extract_request_identity_key(req).unwrap_or_else(|| (fallback)(req))
    })
}

fn make_peer_or_forwarded_extractor(
    trust_forwarded_headers: bool,
    fallback: String,
) -> KeyExtractor {
    Arc::new(move |req: &Request| {
        let peer_ip = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0.ip());

        if trust_forwarded_headers {
            let trusted_proxies = req
                .extensions()
                .get::<std::sync::Arc<syathir_core::AppState>>()
                .map(|s| s.app_config.server.trusted_proxies.as_slice())
                .unwrap_or(&[]);

            let forwarded_joined = req
                .headers()
                .get_all("forwarded")
                .iter()
                .filter_map(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            let forwarded = (!forwarded_joined.is_empty()).then_some(forwarded_joined.as_str());
            let xff_joined = req
                .headers()
                .get_all("x-forwarded-for")
                .iter()
                .filter_map(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            let xff = (!xff_joined.is_empty()).then_some(xff_joined.as_str());
            let x_real = req.headers().get("x-real-ip").and_then(|v| v.to_str().ok());

            syathir_core::extract_client_ip_from_headers(
                peer_ip,
                forwarded,
                xff,
                x_real,
                trusted_proxies,
                &fallback,
            )
        } else {
            peer_ip
                .map(|ip| ip.to_string())
                .unwrap_or_else(|| fallback.clone())
        }
    })
}

pub fn make_ip_extractor(trusted_proxies: Vec<String>) -> KeyExtractor {
    let trust_headers = syathir_core::env_bool("TRUST_PROXY_HEADERS", false);
    Arc::new(move |req: &Request| {
        let peer_ip = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0.ip());

        if !trust_headers {
            return peer_ip
                .map(|ip| ip.to_string())
                .unwrap_or_else(|| DEFAULT_FALLBACK_CLIENT_KEY.to_string());
        }

        let forwarded_joined = req
            .headers()
            .get_all("forwarded")
            .iter()
            .filter_map(|val| val.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let forwarded = (!forwarded_joined.is_empty()).then_some(forwarded_joined.as_str());

        let xff_joined = req
            .headers()
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|val| val.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let x_forwarded_for = (!xff_joined.is_empty()).then_some(xff_joined.as_str());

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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    fn req_with_peer(ip: [u8; 4]) -> Request {
        let mut req = axum::http::Request::builder()
            .uri("/api/v1/resource")
            .body(Body::empty())
            .unwrap();
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::from(ip)), 40000);
        req.extensions_mut()
            .insert(axum::extract::ConnectInfo(addr));
        req
    }

    #[test]
    fn by_api_key_prefers_verified_identity_and_blocks_header_rotation_bypass() {
        let limiter = Limiter::per_minute(10).by_api_key();

        let mut authed = req_with_peer([203, 0, 113, 10]);
        authed
            .extensions_mut()
            .insert(syathir_core::VerifiedIdentity("apikey:key_42".to_string()));
        assert_eq!((limiter.key_extractor)(&authed), "apikey:key_42");

        // Unauthenticated requests rotating arbitrary api-key / x-api-key / Authorization headers
        // must collapse into the same per-IP bucket.
        let mut r1 = req_with_peer([203, 0, 113, 10]);
        r1.headers_mut()
            .insert("api-key", axum::http::HeaderValue::from_static("fake-1"));
        let mut r2 = req_with_peer([203, 0, 113, 10]);
        r2.headers_mut()
            .insert("x-api-key", axum::http::HeaderValue::from_static("fake-2"));
        let mut r3 = req_with_peer([203, 0, 113, 10]);
        r3.headers_mut().insert(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Bearer fake-3"),
        );

        let k1 = (limiter.key_extractor)(&r1);
        let k2 = (limiter.key_extractor)(&r2);
        let k3 = (limiter.key_extractor)(&r3);
        assert_eq!(k1, "unauth:203.0.113.10");
        assert_eq!(k1, k2);
        assert_eq!(k2, k3);

        let other_ip = req_with_peer([203, 0, 113, 11]);
        assert_eq!((limiter.key_extractor)(&other_ip), "unauth:203.0.113.11");
    }

    #[test]
    fn by_session_prefers_verified_identity_and_blocks_cookie_rotation_bypass() {
        let limiter = Limiter::per_minute(10).by_session();

        let mut authed = req_with_peer([198, 51, 100, 5]);
        authed
            .extensions_mut()
            .insert(syathir_core::VerifiedIdentity("user:99".to_string()));
        assert_eq!((limiter.key_extractor)(&authed), "user:99");

        // Unauthenticated requests rotating arbitrary session cookies or Authorization headers
        // must collapse into the same per-IP bucket.
        let mut r1 = req_with_peer([198, 51, 100, 5]);
        r1.headers_mut().insert(
            axum::http::header::COOKIE,
            axum::http::HeaderValue::from_static("syathir_session=rand-a"),
        );
        let mut r2 = req_with_peer([198, 51, 100, 5]);
        r2.headers_mut().insert(
            axum::http::header::COOKIE,
            axum::http::HeaderValue::from_static("syathir_session=rand-b"),
        );

        let k1 = (limiter.key_extractor)(&r1);
        let k2 = (limiter.key_extractor)(&r2);
        assert_eq!(k1, "unauth:198.51.100.5");
        assert_eq!(k1, k2);
    }
}
