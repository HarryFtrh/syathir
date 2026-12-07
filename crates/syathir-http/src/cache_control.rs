use std::fmt;
use std::time::Duration;

use axum::http::header::{HeaderValue, CACHE_CONTROL, VARY};
use axum::response::Response;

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

    pub fn new() -> Self {
        Self::default()
    }

    pub fn public() -> Self {
        Self {
            is_public: true,
            ..Default::default()
        }
    }

    pub fn private() -> Self {
        Self {
            is_private: true,
            ..Default::default()
        }
    }

    pub fn no_cache() -> Self {
        Self {
            no_cache: true,
            ..Default::default()
        }
    }

    pub fn no_store() -> Self {
        Self {
            no_store: true,
            ..Default::default()
        }
    }

    pub fn set_public(mut self) -> Self {
        self.is_public = true;
        self.is_private = false;
        self
    }

    pub fn set_private(mut self) -> Self {
        self.is_private = true;
        self.is_public = false;
        self
    }

    pub fn max_age(mut self, duration: Duration) -> Self {
        self.max_age = Some(duration);
        self
    }

    pub fn s_maxage(mut self, duration: Duration) -> Self {
        self.s_maxage = Some(duration);
        self
    }

    pub fn stale_while_revalidate(mut self, duration: Duration) -> Self {
        self.stale_while_revalidate = Some(duration);
        self
    }

    pub fn stale_if_error(mut self, duration: Duration) -> Self {
        self.stale_if_error = Some(duration);
        self
    }

    pub fn must_revalidate(mut self) -> Self {
        self.must_revalidate = true;
        self
    }

    pub fn proxy_revalidate(mut self) -> Self {
        self.proxy_revalidate = true;
        self
    }

    pub fn immutable(mut self) -> Self {
        self.immutable = true;
        self
    }

    pub fn no_transform(mut self) -> Self {
        self.no_transform = true;
        self
    }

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

pub trait WithCacheControl {

    fn with_cache_control(self, cc: CacheControl) -> Self;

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
