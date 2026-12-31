use std::fmt;

use axum::http::header::{HeaderName, HeaderValue};
use axum::response::Response;

pub const HEADER_CACHE_STATUS: &str = "cache-status";

/// `CacheStatus` type for cache status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheStatus {
    pub cache_name: String,

    pub hit: bool,

    pub fwd: Option<String>,

    pub fwd_status: Option<u16>,

    pub ttl: Option<u64>,

    pub stored: bool,

    pub stale: bool,

    pub detail: Option<String>,
}

impl CacheStatus {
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

    pub fn stored(mut self, stored: bool) -> Self {
        self.stored = stored;
        self
    }

    pub fn stale(mut self, stale: bool) -> Self {
        self.stale = stale;
        self
    }

    pub fn ttl(mut self, ttl_secs: u64) -> Self {
        self.ttl = Some(ttl_secs);
        self
    }

    pub fn fwd(mut self, reason: impl Into<String>) -> Self {
        self.fwd = Some(reason.into());
        self
    }

    pub fn to_header_value(&self) -> HeaderValue {
        HeaderValue::from_str(&self.to_string()).unwrap_or_else(|_| {
            if self.hit {
                HeaderValue::from_static("cache; hit")
            } else {
                HeaderValue::from_static("cache; fwd=miss")
            }
        })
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
            let escaped = detail.replace('\\', "\\\\").replace('"', "\\\"");
            write!(f, "; detail=\"{escaped}\"")?;
        }

        Ok(())
    }
}

/// Trait defining `WithCacheStatus` behavior for cache status.
pub trait WithCacheStatus {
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

    #[test]
    fn test_cache_status_detail_escaping_and_miss_fallback() {
        let mut cs = CacheStatus::hit("syathir-cache");
        cs.detail = Some(r#"key="abc" path=a\b"#.to_string());
        assert_eq!(
            cs.to_string(),
            r#"syathir-cache; hit; detail="key=\"abc\" path=a\\b""#
        );

        let invalid_miss = CacheStatus::miss("bad\r\nname");
        assert_eq!(invalid_miss.to_header_value(), "cache; fwd=miss");

        let invalid_hit = CacheStatus::hit("bad\r\nname");
        assert_eq!(invalid_hit.to_header_value(), "cache; hit");
    }
}
