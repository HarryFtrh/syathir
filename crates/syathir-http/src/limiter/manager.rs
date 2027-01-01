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

/// Controls how [`Limiter`] and [`TieredLimiter`] middleware behave when the
/// underlying rate-limiter driver returns an error (e.g., Redis outage).
#[derive(Clone)]
pub enum FailurePolicy {
    /// Log the backend error and allow the request through without rate limiting.
    FailOpen,
    /// Reject the request with `503 Service Unavailable`.
    FailClosed,
    /// Fall back to a local in-memory [`MemoryLimiter`] so rate limits remain
    /// enforced per-instance during backend outages.
    FallbackMemory(Arc<MemoryLimiter>),
}

impl Default for FailurePolicy {
    fn default() -> Self {
        Self::FallbackMemory(Arc::new(MemoryLimiter::new()))
    }
}

impl std::fmt::Debug for FailurePolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FailOpen => f.write_str("FailurePolicy::FailOpen"),
            Self::FailClosed => f.write_str("FailurePolicy::FailClosed"),
            Self::FallbackMemory(_) => f.write_str("FailurePolicy::FallbackMemory(..)"),
        }
    }
}

#[derive(Clone)]
enum IpKeyStrategy {
    Ip,
    IdentityOrIp,
    Session,
    ApiKey,
    Forwarded {
        trust: bool,
        fallback: String,
        identity_first: bool,
    },
}

/// `Limiter` type for manager.
#[derive(Clone)]
pub struct Limiter {
    pub(crate) driver: Arc<dyn LimiterDriver>,
    pub(crate) limit: u64,
    pub(crate) window: Duration,
    pub(crate) key_extractor: KeyExtractor,
    pub(crate) trusted_proxies: Vec<String>,
    pub(crate) failure_policy: FailurePolicy,
    custom_trusted_proxies: bool,
    ip_strategy: Option<IpKeyStrategy>,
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
            failure_policy: FailurePolicy::default(),
            custom_trusted_proxies: false,
            ip_strategy: None,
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

    pub fn with_failure_policy(mut self, policy: FailurePolicy) -> Self {
        self.failure_policy = policy;
        self
    }

    fn rebuild_ip_extractor(&mut self) {
        let Some(ref strategy) = self.ip_strategy else {
            return;
        };
        let proxies = self.trusted_proxies.clone();
        let prefer_local = self.custom_trusted_proxies;
        self.key_extractor = match strategy {
            IpKeyStrategy::Ip => make_ip_extractor_with_preference(proxies, prefer_local),
            IpKeyStrategy::IdentityOrIp => make_identity_or_fallback_extractor(
                make_ip_extractor_with_preference(proxies, prefer_local),
            ),
            IpKeyStrategy::Session | IpKeyStrategy::ApiKey => {
                let ip_fallback = make_ip_extractor_with_preference(proxies, prefer_local);
                Arc::new(move |req: &Request| {
                    if let Some(verified) = req.extensions().get::<syathir_core::VerifiedIdentity>()
                    {
                        if !verified.0.is_empty() {
                            return verified.0.clone();
                        }
                    }
                    format!("unauth:{}", (ip_fallback)(req))
                })
            }
            IpKeyStrategy::Forwarded {
                trust,
                fallback,
                identity_first,
            } => {
                let ip_fallback = make_peer_or_forwarded_extractor(
                    *trust,
                    fallback.clone(),
                    proxies,
                    self.custom_trusted_proxies,
                );
                if *identity_first {
                    make_identity_or_fallback_extractor(ip_fallback)
                } else {
                    ip_fallback
                }
            }
        };
    }

    pub fn with_trusted_proxies(mut self, proxies: Vec<String>) -> Self {
        self.trusted_proxies = proxies;
        self.custom_trusted_proxies = true;
        self.rebuild_ip_extractor();
        self
    }

    /// Key strictly by authenticated credential / session / API key / isolation scope, without using IP.
    pub fn by_identity(mut self) -> Self {
        self.ip_strategy = None;
        self.key_extractor = make_identity_extractor();
        self
    }

    /// Opt-in: key by identity first, falling back to client IP only for anonymous requests.
    pub fn by_identity_or_ip(mut self) -> Self {
        self.ip_strategy = Some(IpKeyStrategy::IdentityOrIp);
        self.rebuild_ip_extractor();
        self
    }

    /// Key by verified identity, falling back to client IP for unauthenticated callers
    /// so rotating arbitrary unverified session cookies or `Authorization` headers cannot bypass limits.
    pub fn by_session(mut self) -> Self {
        self.ip_strategy = Some(IpKeyStrategy::Session);
        self.rebuild_ip_extractor();
        self
    }

    /// Key by verified identity, falling back to client IP for unauthenticated callers
    /// so rotating arbitrary unverified API key or `Authorization` headers cannot bypass limits.
    pub fn by_api_key(mut self) -> Self {
        self.ip_strategy = Some(IpKeyStrategy::ApiKey);
        self.rebuild_ip_extractor();
        self
    }

    /// Key by resolved tenant / isolation scopes extension (no IP).
    pub fn by_tenant(mut self) -> Self {
        self.ip_strategy = None;
        self.key_extractor = Arc::new(|req: &Request| {
            extract_scope_key(req).unwrap_or_else(|| DEFAULT_FALLBACK_HEADER_KEY.to_string())
        });
        self
    }

    pub fn by_ip(mut self) -> Self {
        self.ip_strategy = Some(IpKeyStrategy::Ip);
        self.rebuild_ip_extractor();
        self
    }

    pub fn by_header(mut self, header_name: &'static str) -> Self {
        self.ip_strategy = None;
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
        self.ip_strategy = None;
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
        self.ip_strategy = Some(IpKeyStrategy::Forwarded {
            trust,
            fallback,
            identity_first: true,
        });
        self.rebuild_ip_extractor();
        self
    }

    /// Build a [`Limiter`] defaulting key strategy from `LIMITER_KEY` / `RATE_LIMIT_KEY`
    /// (`identity` by default — never uses IP unless `LIMITER_KEY=ip` or `identity_or_ip`),
    /// and proxy header trust from `TRUST_PROXY_HEADERS` (false by default).
    pub fn from_env_limits(limit: u64, window: Duration) -> Self {
        let strategy = std::env::var("LIMITER_KEY")
            .or_else(|_| std::env::var("RATE_LIMIT_KEY"))
            .unwrap_or_else(|_| syathir_core::config::DEFAULT_RATE_LIMIT_KEY_BY.to_string());
        Self::from_env_limits_for_strategy(
            limit,
            window,
            &strategy,
            syathir_core::default_trusted_proxies(),
        )
    }

    pub(crate) fn from_env_limits_for_strategy(
        limit: u64,
        window: Duration,
        strategy: &str,
        trusted_proxies: Vec<String>,
    ) -> Self {
        let trust = syathir_core::env_bool("TRUST_PROXY_HEADERS", false);
        let fallback = syathir_core::env_or("RATE_LIMIT_FALLBACK_KEY", DEFAULT_FALLBACK_CLIENT_KEY);
        let mut limiter = Self::new(limit, window);
        limiter.trusted_proxies = trusted_proxies;
        let trimmed = strategy.trim();
        if matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "identity_or_ip" | "ip"
        ) {
            limiter.ip_strategy = Some(IpKeyStrategy::Forwarded {
                trust,
                fallback,
                identity_first: !trimmed.eq_ignore_ascii_case("ip"),
            });
            limiter.rebuild_ip_extractor();
            return limiter;
        }
        limiter.with_key_strategy(trimmed)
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
    trusted_proxies: Vec<String>,
    prefer_local_proxies: bool,
) -> KeyExtractor {
    Arc::new(move |req: &Request| {
        let peer_ip = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0.ip());

        if trust_forwarded_headers {
            let effective_proxies = if prefer_local_proxies {
                trusted_proxies.as_slice()
            } else {
                req.extensions()
                    .get::<std::sync::Arc<syathir_core::AppState>>()
                    .map_or(trusted_proxies.as_slice(), |s| {
                        s.app_config.server.trusted_proxies.as_slice()
                    })
            };

            crate::response::resolve_request_client_ip(
                req.headers(),
                peer_ip,
                effective_proxies,
                &fallback,
            )
        } else {
            peer_ip.map_or_else(|| fallback.clone(), |ip| ip.to_string())
        }
    })
}

fn make_ip_extractor_with_preference(
    trusted_proxies: Vec<String>,
    prefer_local_proxies: bool,
) -> KeyExtractor {
    let trust_headers = syathir_core::env_bool("TRUST_PROXY_HEADERS", false);
    Arc::new(move |req: &Request| {
        let peer_ip = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0.ip());

        if !trust_headers {
            return peer_ip.map_or_else(
                || DEFAULT_FALLBACK_CLIENT_KEY.to_string(),
                |ip| ip.to_string(),
            );
        }

        let effective_proxies = if prefer_local_proxies {
            trusted_proxies.as_slice()
        } else {
            req.extensions()
                .get::<std::sync::Arc<syathir_core::AppState>>()
                .map_or(trusted_proxies.as_slice(), |s| {
                    s.app_config.server.trusted_proxies.as_slice()
                })
        };

        crate::response::resolve_request_client_ip(
            req.headers(),
            peer_ip,
            effective_proxies,
            DEFAULT_FALLBACK_CLIENT_KEY,
        )
    })
}

pub fn make_ip_extractor(trusted_proxies: Vec<String>) -> KeyExtractor {
    make_ip_extractor_with_preference(trusted_proxies, false)
}

/// `RateLimitTier` type for manager.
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

/// `TieredLimiter` type for manager.
#[derive(Clone)]
pub struct TieredLimiter {
    pub(crate) driver: Arc<dyn LimiterDriver>,
    pub(crate) resolver: TierResolver,
    pub(crate) failure_policy: FailurePolicy,
}

impl TieredLimiter {
    pub fn new<F>(resolver: F) -> Self
    where
        F: Fn(&Request) -> RateLimitTier + Send + Sync + 'static,
    {
        Self {
            driver: Arc::new(MemoryLimiter::new()),
            resolver: Arc::new(resolver),
            failure_policy: FailurePolicy::default(),
        }
    }

    pub fn with_driver(mut self, driver: Arc<dyn LimiterDriver>) -> Self {
        self.driver = driver;
        self
    }

    pub fn with_failure_policy(mut self, policy: FailurePolicy) -> Self {
        self.failure_policy = policy;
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

    #[tokio::test]
    async fn tiered_limiter_resolves_independent_tiers_and_resets() {
        let tiered = TieredLimiter::new(|req: &Request| {
            let plan = req
                .headers()
                .get("x-plan")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("free");
            if plan == "pro" {
                RateLimitTier::per_minute("tier:pro", 3)
            } else {
                RateLimitTier::per_minute("tier:free", 1)
            }
        });

        let free_req = axum::http::Request::builder()
            .uri("/api/items")
            .body(Body::empty())
            .unwrap();
        let pro_req = axum::http::Request::builder()
            .uri("/api/items")
            .header("x-plan", "pro")
            .body(Body::empty())
            .unwrap();

        let free_tier = (tiered.resolver)(&free_req);
        let pro_tier = (tiered.resolver)(&pro_req);
        assert_eq!(free_tier.key, "tier:free");
        assert_eq!(free_tier.limit, 1);
        assert_eq!(pro_tier.key, "tier:pro");
        assert_eq!(pro_tier.limit, 3);

        // Exhaust free tier
        assert!(tiered.check(&free_tier).await.unwrap().allowed);
        assert!(!tiered.check(&free_tier).await.unwrap().allowed);

        // Pro tier remains unaffected
        let pro_status = tiered.check(&pro_tier).await.unwrap();
        assert!(pro_status.allowed);
        assert_eq!(pro_status.remaining, 2);

        // Resetting free tier restores it
        tiered.reset(&free_tier.key).await.unwrap();
        assert!(tiered.check(&free_tier).await.unwrap().allowed);
    }

    #[test]
    fn with_forwarded_headers_uses_configured_trusted_proxies_without_app_state() {
        let limiter_before = Limiter::per_minute(10)
            .with_trusted_proxies(vec!["10.0.0.1".to_string()])
            .with_forwarded_headers(true);
        let limiter_after = Limiter::per_minute(10)
            .with_forwarded_headers(true)
            .with_trusted_proxies(vec!["10.0.0.1".to_string()]);

        let mut req = req_with_peer([10, 0, 0, 1]);
        req.headers_mut().insert(
            "x-forwarded-for",
            axum::http::HeaderValue::from_static("198.51.100.77"),
        );

        assert_eq!((limiter_before.key_extractor)(&req), "198.51.100.77");
        assert_eq!((limiter_after.key_extractor)(&req), "198.51.100.77");

        // Untrusted peer IP must not trust X-Forwarded-For
        let mut untrusted_req = req_with_peer([10, 0, 0, 2]);
        untrusted_req.headers_mut().insert(
            "x-forwarded-for",
            axum::http::HeaderValue::from_static("198.51.100.77"),
        );
        assert_eq!((limiter_before.key_extractor)(&untrusted_req), "10.0.0.2");
        assert_eq!((limiter_after.key_extractor)(&untrusted_req), "10.0.0.2");
    }

    #[test]
    fn by_ip_and_identity_or_ip_rebuild_when_trusted_proxies_set_afterwards() {
        let ip_limiter = Limiter::from_env_limits_for_strategy(10, WINDOW_PER_MINUTE, "ip", vec![])
            .with_trusted_proxies(vec!["10.0.0.1".to_string()]);
        let id_or_ip_limiter = Limiter::per_minute(10)
            .by_identity_or_ip()
            .with_trusted_proxies(vec!["10.0.0.1".to_string()]);

        // Ensure `by_key` custom extractor is NOT overwritten by `with_trusted_proxies`.
        let custom = Limiter::per_minute(10)
            .by_key(|_| "custom-key".to_string())
            .with_trusted_proxies(vec!["10.0.0.1".to_string()]);

        let req = req_with_peer([10, 0, 0, 1]);
        assert_eq!(ip_limiter.trusted_proxies, vec!["10.0.0.1"]);
        assert_eq!(id_or_ip_limiter.trusted_proxies, vec!["10.0.0.1"]);
        assert_eq!((custom.key_extractor)(&req), "custom-key");

        // Explicit `.with_trusted_proxies(vec![])` overrides AppState trusted_proxies.
        let mut app_cfg = syathir_core::AppConfig::default();
        app_cfg.server.trusted_proxies = vec!["10.0.0.1".to_string()];
        let app_state = std::sync::Arc::new(syathir_core::AppState::new(app_cfg));

        let strict_limiter = Limiter::per_minute(10)
            .with_forwarded_headers(true)
            .with_trusted_proxies(vec![]);
        let mut req_with_state = req_with_peer([10, 0, 0, 1]);
        req_with_state.extensions_mut().insert(app_state);
        req_with_state.headers_mut().insert(
            "x-forwarded-for",
            axum::http::HeaderValue::from_static("198.51.100.88"),
        );
        assert_eq!((strict_limiter.key_extractor)(&req_with_state), "10.0.0.1");
    }
}
