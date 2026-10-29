//! RFC 9111 HTTP Caching directives and type-safe `Cache-Control` builder.
//!
//! Complies with the official [RFC 9111](https://www.rfc-editor.org/rfc/rfc9111.html)
//! specification (superseding RFC 7234), supporting modern CDN edge-caching features
//! such as `stale-while-revalidate` (RFC 5861) and `immutable` (RFC 8246).

use std::fmt;
use std::time::Duration;

use axum::http::header::{HeaderValue, CACHE_CONTROL, VARY};
use axum::response::Response;

/// Structured representation of RFC 9111 `Cache-Control` directives.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CacheControl {
    pub is_public: bool,
    pub is_private: bool,
    pub no_cache: bool,
    pub no_store: bool,
    pub no_transform: bool,
    pub must_revalidate: bool,
    pub proxy_revalidate: bool,
    pub must_understand: bool,
    pub immutable: bool,
    pub max_age: Option<Duration>,
    pub s_maxage: Option<Duration>,
    pub stale_while_revalidate: Option<Duration>,
    pub stale_if_error: Option<Duration>,
}

impl CacheControl {
    /// Create an empty CacheControl directive builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Public caching allowed by shared caches (e.g. CDNs, proxies).
    pub fn public() -> Self {
        Self {
            is_public: true,
            ..Default::default()
        }
    }

    /// Response is private to a single user and MUST NOT be stored by shared caches.
    pub fn private() -> Self {
        Self {
            is_private: true,
            ..Default::default()
        }
    }

    /// Caches must submit the request to the origin server for validation before releasing cached copy.
    pub fn no_cache() -> Self {
        Self {
            no_cache: true,
            ..Default::default()
        }
    }

    /// Caches MUST NOT store any part of either this response or the request that produced it.
    pub fn no_store() -> Self {
        Self {
            no_store: true,
            ..Default::default()
        }
    }

    /// Mark as public cacheable.
    pub fn set_public(mut self) -> Self {
        self.is_public = true;
        self.is_private = false;
        self
    }

    /// Mark as private cacheable.
    pub fn set_private(mut self) -> Self {
        self.is_private = true;
        self.is_public = false;
        self
    }

    /// Set `max-age` in seconds.
    pub fn max_age(mut self, duration: Duration) -> Self {
        self.max_age = Some(duration);
        self
    }

    /// Set `s-maxage` (shared cache / CDN max age) in seconds.
    pub fn s_maxage(mut self, duration: Duration) -> Self {
        self.s_maxage = Some(duration);
        self
    }

    /// Set `stale-while-revalidate` in seconds (RFC 5861).
    pub fn stale_while_revalidate(mut self, duration: Duration) -> Self {
        self.stale_while_revalidate = Some(duration);
        self
    }

    /// Set `stale-if-error` in seconds (RFC 5861).
    pub fn stale_if_error(mut self, duration: Duration) -> Self {
        self.stale_if_error = Some(duration);
        self
    }

    /// Set `must-revalidate`.
    pub fn must_revalidate(mut self) -> Self {
        self.must_revalidate = true;
        self
    }

    /// Set `proxy-revalidate`.
    pub fn proxy_revalidate(mut self) -> Self {
        self.proxy_revalidate = true;
        self
    }

    /// Set `immutable` (RFC 8246).
    pub fn immutable(mut self) -> Self {
        self.immutable = true;
        self
    }

    /// Set `no-transform` (prevents intermediate proxies from altering media encoding).
    pub fn no_transform(mut self) -> Self {
        self.no_transform = true;
        self
    }

    /// Convert into an Axum `HeaderValue`.
    pub fn to_header_value(&self) -> HeaderValue {
        let stringified = self.to_string();
        HeaderValue::from_str(&stringified).unwrap_or_else(|_| HeaderValue::from_static("no-cache"))
    }
}

impl fmt::Display for CacheControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();

        if self.no_store {
            parts.push("no-store".to_string());
        }
        if self.no_cache {
            parts.push("no-cache".to_string());
        }
        if self.is_public {
            parts.push("public".to_string());
        }
        if self.is_private {
            parts.push("private".to_string());
        }
        if self.must_revalidate {
            parts.push("must-revalidate".to_string());
        }
        if self.proxy_revalidate {
            parts.push("proxy-revalidate".to_string());
        }
        if self.immutable {
            parts.push("immutable".to_string());
        }
        if self.no_transform {
            parts.push("no-transform".to_string());
        }

        if let Some(d) = self.max_age {
            parts.push(format!("max-age={}", d.as_secs()));
        }
        if let Some(d) = self.s_maxage {
            parts.push(format!("s-maxage={}", d.as_secs()));
        }
        if let Some(d) = self.stale_while_revalidate {
            parts.push(format!("stale-while-revalidate={}", d.as_secs()));
        }
        if let Some(d) = self.stale_if_error {
            parts.push(format!("stale-if-error={}", d.as_secs()));
        }

        write!(f, "{}", parts.join(", "))
    }
}

impl From<CacheControl> for HeaderValue {
    fn from(cc: CacheControl) -> Self {
        cc.to_header_value()
    }
}

/// Extension trait for attaching RFC 9111 `Cache-Control` and `Vary` headers to responses.
pub trait WithCacheControl {
    /// Attach a structured RFC 9111 `Cache-Control` header.
    fn with_cache_control(self, cc: CacheControl) -> Self;

    /// Attach a `Vary` header with the specified request headers (e.g. `&["Accept-Encoding", "Origin"]`).
    fn with_vary(self, headers: &[&str]) -> Self;
}

impl WithCacheControl for Response {
    fn with_cache_control(mut self, cc: CacheControl) -> Self {
        self.headers_mut().insert(CACHE_CONTROL, cc.to_header_value());
        self
    }

    fn with_vary(mut self, headers: &[&str]) -> Self {
        if !headers.is_empty() {
            let joined = headers.join(", ");
            if let Ok(val) = HeaderValue::from_str(&joined) {
                self.headers_mut().insert(VARY, val);
            }
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cache_control_builder() {
        let cc = CacheControl::public()
            .max_age(Duration::from_secs(3600))
            .s_maxage(Duration::from_secs(7200))
            .stale_while_revalidate(Duration::from_secs(60))
            .immutable();

        let s = cc.to_string();
        assert!(s.contains("public"));
        assert!(s.contains("max-age=3600"));
        assert!(s.contains("s-maxage=7200"));
        assert!(s.contains("stale-while-revalidate=60"));
        assert!(s.contains("immutable"));
    }

    #[test]
    fn test_cache_control_no_store() {
        let cc = CacheControl::no_store();
        assert_eq!(cc.to_string(), "no-store");
    }

    #[test]
    fn test_response_extension() {
        let res = Response::builder()
            .status(200)
            .body(axum::body::Body::empty())
            .unwrap()
            .with_cache_control(CacheControl::public().max_age(Duration::from_secs(300)))
            .with_vary(&["Accept-Encoding", "Accept"]);

        let headers = res.headers();
        assert_eq!(headers.get(CACHE_CONTROL).unwrap(), "public, max-age=300");
        assert_eq!(headers.get(VARY).unwrap(), "Accept-Encoding, Accept");
    }
}
