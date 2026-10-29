//! IETF RFC 9211 The `Cache-Status` HTTP Response Header.
//!
//! Complies with the official [RFC 9211](https://www.rfc-editor.org/rfc/rfc9211.html) specification.
//! Enables origin servers, reverse proxies, and CDN edge caches to describe how a cached
//! response was generated (`hit`, `miss`, `stale`, `stored`, `ttl`) replacing non-standard
//! legacy headers such as `X-Cache`.

use std::fmt;

use axum::http::header::{HeaderName, HeaderValue};
use axum::response::Response;

/// Standard IETF RFC 9211 header name.
pub const HEADER_CACHE_STATUS: &str = "cache-status";

/// Structured representation of an RFC 9211 Cache-Status entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheStatus {
    /// Identifier for the cache (e.g. `"syathir-cache"`, `"edge-proxy"`).
    pub cache_name: String,
    /// Indicates that the cache had a fresh response and served it directly.
    pub hit: bool,
    /// Reason why the request was forwarded to origin (`"uri-miss"`, `"vary-miss"`, `"miss"`, `"request"`).
    pub fwd: Option<String>,
    /// HTTP status code received from downstream origin when forwarded.
    pub fwd_status: Option<u16>,
    /// Time-to-live remaining in seconds.
    pub ttl: Option<u64>,
    /// Whether the response was written into cache storage.
    pub stored: bool,
    /// Whether a stale response was served (e.g. stale-while-revalidate or stale-if-error).
    pub stale: bool,
    /// Optional structured details string.
    pub detail: Option<String>,
}

impl CacheStatus {
    /// Create a cache hit status for the given cache identifier.
    pub fn hit(cache_name: impl Into<String>) -> Self {
        Self {
            cache_name: cache_name.into(),
            hit: true,
            fwd: None,
            fwd_status: None,
            ttl: None,
            stored: false,
            stale: false,
            detail: None,
        }
    }

    /// Create a cache miss status (request forwarded to origin).
    pub fn miss(cache_name: impl Into<String>) -> Self {
        Self {
            cache_name: cache_name.into(),
            hit: false,
            fwd: Some("uri-miss".to_string()),
            fwd_status: None,
            ttl: None,
            stored: false,
            stale: false,
            detail: None,
        }
    }

    /// Mark that the response was stored in cache.
    pub fn stored(mut self, stored: bool) -> Self {
        self.stored = stored;
        self
    }

    /// Mark that a stale cached response was served.
    pub fn stale(mut self, stale: bool) -> Self {
        self.stale = stale;
        self
    }

    /// Set remaining TTL in seconds.
    pub fn ttl(mut self, ttl_secs: u64) -> Self {
        self.ttl = Some(ttl_secs);
        self
    }

    /// Set forward reason.
    pub fn fwd(mut self, reason: impl Into<String>) -> Self {
        self.fwd = Some(reason.into());
        self
    }

    /// Convert into standard Axum `HeaderValue`.
    pub fn to_header_value(&self) -> HeaderValue {
        HeaderValue::from_str(&self.to_string())
            .unwrap_or_else(|_| HeaderValue::from_static("syathir; hit"))
    }
}

impl fmt::Display for CacheStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.cache_name)?;

        if self.hit {
            write!(f, "; hit")?;
        }
        if let Some(ref fwd) = self.fwd {
            write!(f, "; fwd={fwd}")?;
        }
        if let Some(status) = self.fwd_status {
            write!(f, "; fwd-status={status}")?;
        }
        if let Some(ttl) = self.ttl {
            write!(f, "; ttl={ttl}")?;
        }
        if self.stored {
            write!(f, "; stored")?;
        }
        if self.stale {
            write!(f, "; stale")?;
        }
        if let Some(ref detail) = self.detail {
            write!(f, "; detail=\"{detail}\"")?;
        }

        Ok(())
    }
}

/// Extension trait for appending RFC 9211 `Cache-Status` headers to responses.
pub trait WithCacheStatus {
    /// Append an RFC 9211 `Cache-Status` header.
    fn with_cache_status(self, cs: CacheStatus) -> Self;
}

impl WithCacheStatus for Response {
    fn with_cache_status(mut self, cs: CacheStatus) -> Self {
        self.headers_mut().insert(
            HeaderName::from_static("cache-status"),
            cs.to_header_value(),
        );
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cache_status_hit_formatting() {
        let cs = CacheStatus::hit("syathir-cache").ttl(3600);
        assert_eq!(cs.to_string(), "syathir-cache; hit; ttl=3600");
    }

    #[test]
    fn test_cache_status_miss_and_stored() {
        let cs = CacheStatus::miss("syathir-cache").stored(true);
        assert_eq!(cs.to_string(), "syathir-cache; fwd=uri-miss; stored");
    }

    #[test]
    fn test_cache_status_stale() {
        let cs = CacheStatus::hit("syathir-cache").stale(true);
        assert_eq!(cs.to_string(), "syathir-cache; hit; stale");
    }
}
