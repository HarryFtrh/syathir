use std::fmt;
use std::time::Duration;

use axum::http::header::{HeaderValue, CACHE_CONTROL, VARY};
use axum::response::Response;

/// `CacheControl` type for cache control.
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

    pub fn must_understand(mut self) -> Self {
        self.must_understand = true;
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
        if self.must_understand {
            parts.push("must-understand".to_string());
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

/// Trait defining `WithCacheControl` behavior for cache control.
pub trait WithCacheControl {
    fn with_cache_control(self, cc: CacheControl) -> Self;

    fn with_vary(self, headers: &[&str]) -> Self;
}

impl WithCacheControl for Response {
    fn with_cache_control(mut self, cc: CacheControl) -> Self {
        self.headers_mut()
            .insert(CACHE_CONTROL, cc.to_header_value());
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

fn is_restricted_cache_control(headers: &axum::http::HeaderMap) -> bool {
    headers.get_all(CACHE_CONTROL).iter().any(|val| {
        val.to_str().ok().is_none_or(|raw| {
            raw.split(',').any(|directive| {
                let name = directive
                    .split('=')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                matches!(name.as_str(), "private" | "no-store" | "no-cache")
            })
        })
    })
}

/// Apply public `Cache-Control: max-age=..., stale-while-revalidate=...` and `Cache-Status` headers
/// for unauthenticated responses, automatically downgrading authenticated or cookie-setting responses
/// to `private, no-store` without overriding existing `private`, `no-store`, or `no-cache` headers.
pub async fn swr_cache_control_middleware(
    req: axum::extract::Request,
    next: axum::middleware::Next,
    fresh_seconds: u32,
    stale_seconds: u32,
) -> Response {
    let is_cacheable_method = matches!(
        *req.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    );
    let has_auth = req
        .headers()
        .contains_key(axum::http::header::AUTHORIZATION)
        || req.headers().contains_key(axum::http::header::COOKIE)
        || req
            .headers()
            .contains_key(axum::http::header::HeaderName::from_static("x-api-key"))
        || req
            .headers()
            .contains_key(axum::http::header::HeaderName::from_static("api-key"))
        || req
            .headers()
            .contains_key(axum::http::header::HeaderName::from_static("client-cert"))
        || req
            .extensions()
            .get::<syathir_core::VerifiedIdentity>()
            .is_some()
        || req
            .extensions()
            .get::<syathir_core::IsolationScopes>()
            .is_some_and(|scopes| !scopes.is_empty());
    let state_app_name = req
        .extensions()
        .get::<std::sync::Arc<syathir_core::AppState>>()
        .map(|s| s.app_config.server.name.clone());
    let mut resp = next.run(req).await;
    if !is_cacheable_method || !resp.status().is_success() {
        return resp;
    }
    if is_restricted_cache_control(resp.headers()) {
        return resp;
    }
    if has_auth || resp.headers().contains_key(axum::http::header::SET_COOKIE) {
        resp.headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
        return resp;
    }
    let cc = CacheControl::public()
        .max_age(Duration::from_secs(fresh_seconds as u64))
        .stale_while_revalidate(Duration::from_secs(stale_seconds as u64));
    resp.headers_mut()
        .insert(CACHE_CONTROL, cc.to_header_value());

    let raw_name = state_app_name.or_else(|| std::env::var("APP_NAME").ok());
    let app_token: String = raw_name
        .map(|s| {
            s.trim()
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "app".to_string());
    let cache_status_val = format!("{app_token}; fwd=uri-miss; ttl={fresh_seconds}");
    if let Ok(cs_val) = HeaderValue::from_str(&cache_status_val) {
        resp.headers_mut().insert(
            axum::http::header::HeaderName::from_static("cache-status"),
            cs_val,
        );
    }

    resp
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

    #[tokio::test]
    async fn test_swr_preserves_restricted_cache_control_and_respects_auth_headers() {
        use axum::routing::get;
        use axum::Router;
        use tower::ServiceExt;

        let app = Router::new()
            .route(
                "/private",
                get(|| async {
                    Response::builder()
                        .status(200)
                        .header(CACHE_CONTROL, "private, max-age=60")
                        .body(axum::body::Body::from("secret"))
                        .unwrap()
                }),
            )
            .route(
                "/no-store",
                get(|| async {
                    Response::builder()
                        .status(200)
                        .header(CACHE_CONTROL, "no-store")
                        .body(axum::body::Body::from("secret"))
                        .unwrap()
                }),
            )
            .route(
                "/no-cache",
                get(|| async {
                    Response::builder()
                        .status(200)
                        .header(CACHE_CONTROL, "no-cache, must-revalidate")
                        .body(axum::body::Body::from("fresh"))
                        .unwrap()
                }),
            )
            .route("/open", get(|| async { "ok" }))
            .layer(axum::middleware::from_fn(
                |req: axum::extract::Request, next: axum::middleware::Next| {
                    swr_cache_control_middleware(req, next, 60, 120)
                },
            ));

        for (path, expected) in [
            ("/private", "private, max-age=60"),
            ("/no-store", "no-store"),
            ("/no-cache", "no-cache, must-revalidate"),
        ] {
            let res = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(path)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.headers().get(CACHE_CONTROL).unwrap(), expected);

            // Restricted handler directive is preserved even on authenticated requests.
            let authed_res = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(path)
                        .header(axum::http::header::AUTHORIZATION, "Bearer tok")
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(authed_res.headers().get(CACHE_CONTROL).unwrap(), expected);
        }

        for (hdr, val) in [
            ("authorization", "Bearer tok"),
            ("cookie", "sid=abc"),
            ("x-api-key", "sk_live_123"),
            ("api-key", "sk_live_456"),
            ("client-cert", "MIIB..."),
        ] {
            let res = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri("/open")
                        .header(hdr, val)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                res.headers().get(CACHE_CONTROL).unwrap(),
                "private, no-store"
            );
        }

        // VerifiedIdentity extension must downgrade to private, no-store.
        let mut verified_req = axum::http::Request::builder()
            .uri("/open")
            .body(axum::body::Body::empty())
            .unwrap();
        verified_req
            .extensions_mut()
            .insert(syathir_core::VerifiedIdentity("user:42".to_string()));
        let verified_res = app.clone().oneshot(verified_req).await.unwrap();
        assert_eq!(
            verified_res.headers().get(CACHE_CONTROL).unwrap(),
            "private, no-store"
        );

        // Non-empty IsolationScopes extension must downgrade to private, no-store.
        let mut scoped_req = axum::http::Request::builder()
            .uri("/open")
            .body(axum::body::Body::empty())
            .unwrap();
        let mut scopes = syathir_core::IsolationScopes::new();
        scopes.push("tenant", "acme");
        scoped_req.extensions_mut().insert(scopes);
        let scoped_res = app.clone().oneshot(scoped_req).await.unwrap();
        assert_eq!(
            scoped_res.headers().get(CACHE_CONTROL).unwrap(),
            "private, no-store"
        );

        // Empty IsolationScopes extension remains cacheable as public.
        let mut empty_scope_req = axum::http::Request::builder()
            .uri("/open")
            .body(axum::body::Body::empty())
            .unwrap();
        empty_scope_req
            .extensions_mut()
            .insert(syathir_core::IsolationScopes::new());
        let empty_scope_res = app.clone().oneshot(empty_scope_req).await.unwrap();
        assert_eq!(
            empty_scope_res.headers().get(CACHE_CONTROL).unwrap(),
            "public, max-age=60, stale-while-revalidate=120"
        );

        let public_res = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/open")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            public_res.headers().get(CACHE_CONTROL).unwrap(),
            "public, max-age=60, stale-while-revalidate=120"
        );
    }
}
