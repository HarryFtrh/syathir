//! CSRF (Cross-Site Request Forgery) protection middleware.
//!
//! Enforces Double-Submit Cookie pattern for state-changing HTTP methods
//! (`POST`, `PUT`, `PATCH`, `DELETE`), preventing unauthorized third-party requests.

use std::sync::Arc;

use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use uuid::Uuid;

use crate::response::ApiError;

/// Configuration options for CSRF protection.
#[derive(Debug, Clone)]
pub struct CsrfConfig {
    /// Name of the cookie storing the CSRF token. Default: `_syathir_csrf`.
    pub cookie_name: String,
    /// Header name where the client must pass the CSRF token. Default: `x-csrf-token`.
    pub header_name: String,
    /// Whether to set the `Secure` flag on the cookie.
    pub cookie_secure: bool,
    /// Path for the cookie. Default: `/`.
    pub cookie_path: String,
    /// SameSite attribute: `Lax`, `Strict`, `None`. Default: `Lax`.
    pub cookie_same_site: String,
    /// Domain attribute for the CSRF cookie.
    pub cookie_domain: Option<String>,
}

pub const DEFAULT_CSRF_COOKIE_NAME: &str = syathir_core::config::DEFAULT_CSRF_COOKIE_NAME;
pub const DEFAULT_CSRF_HEADER_NAME: &str = syathir_core::config::DEFAULT_CSRF_HEADER_NAME;
pub const DEFAULT_CSRF_COOKIE_PATH: &str = syathir_core::config::DEFAULT_CSRF_COOKIE_PATH;
pub const DEFAULT_CSRF_COOKIE_SAME_SITE: &str = "Lax";

impl Default for CsrfConfig {
    fn default() -> Self {
        Self {
            cookie_name: DEFAULT_CSRF_COOKIE_NAME.to_string(),
            header_name: DEFAULT_CSRF_HEADER_NAME.to_string(),
            cookie_secure: false,
            cookie_path: DEFAULT_CSRF_COOKIE_PATH.to_string(),
            cookie_same_site: DEFAULT_CSRF_COOKIE_SAME_SITE.to_string(),
            cookie_domain: None,
        }
    }
}

impl CsrfConfig {
    /// Build CSRF configuration inspecting environment (`APP_ENV=production` enables `cookie_secure`).
    pub fn from_env() -> Self {
        let is_prod = syathir_core::is_production();
        Self {
            cookie_name: syathir_core::env_or("CSRF_COOKIE_NAME", DEFAULT_CSRF_COOKIE_NAME),
            header_name: syathir_core::env_or("CSRF_HEADER_NAME", DEFAULT_CSRF_HEADER_NAME),
            cookie_secure: is_prod,
            cookie_path: syathir_core::env_or("CSRF_COOKIE_PATH", DEFAULT_CSRF_COOKIE_PATH),
            cookie_same_site: syathir_core::env_or("CSRF_COOKIE_SAME_SITE", DEFAULT_CSRF_COOKIE_SAME_SITE),
            cookie_domain: std::env::var("CSRF_COOKIE_DOMAIN").ok().filter(|s| !s.trim().is_empty()),
        }
    }

    /// Explicitly configure the `Secure` cookie flag.
    pub fn secure(mut self, secure: bool) -> Self {
        self.cookie_secure = secure;
        self
    }
}

/// Extractor & Extension wrapper holding the active CSRF token for the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsrfToken(pub String);

impl std::ops::Deref for CsrfToken {
    type Target = str;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Thread-safe CSRF protection service.
#[derive(Clone)]
pub struct CsrfProtection {
    config: Arc<CsrfConfig>,
}

impl CsrfProtection {
    pub fn new() -> Self {
        Self::with_config(CsrfConfig::from_env())
    }

    pub fn with_config(config: CsrfConfig) -> Self {
        Self {
            config: Arc::new(config),
        }
    }

    pub fn config(&self) -> &CsrfConfig {
        &self.config
    }

    fn extract_cookie_token(&self, headers: &HeaderMap) -> Option<String> {
        for cookie_header in headers.get_all(axum::http::header::COOKIE) {
            let Ok(cookie_str) = cookie_header.to_str() else {
                continue;
            };
            for pair in cookie_str.split(';') {
                let mut parts = pair.trim().splitn(2, '=');
                if let (Some(name), Some(val)) = (parts.next(), parts.next()) {
                    if name.trim() == self.config.cookie_name {
                        let val = val.trim();
                        if !val.is_empty() {
                            return Some(val.to_string());
                        }
                    }
                }
            }
        }
        None
    }

    fn extract_header_token(&self, headers: &HeaderMap) -> Option<String> {
        if let Some(val) = headers.get(&self.config.header_name) {
            if let Ok(s) = val.to_str() {
                return Some(s.trim().to_string());
            }
        }
        // Fallback checks for modern standards and common header conventions
        for candidate in &["csrf-token", "xsrf-token", "x-xsrf-token", "x-csrf-token"] {
            if let Some(val) = headers.get(*candidate) {
                if let Ok(s) = val.to_str() {
                    return Some(s.trim().to_string());
                }
            }
        }
        None
    }

    fn build_set_cookie_header(&self, token: &str) -> Option<HeaderValue> {
        let secure = self.config.cookie_secure
            || syathir_core::is_production()
            || self.config.cookie_same_site.eq_ignore_ascii_case("none");
        let secure_suffix = if secure { "; Secure" } else { "" };
        let domain_suffix = if let Some(ref d) = self.config.cookie_domain {
            format!("; Domain={d}")
        } else {
            String::new()
        };
        let cookie_str = format!(
            "{}={}; Path={}; SameSite={}{}{}",
            self.config.cookie_name,
            token,
            self.config.cookie_path,
            self.config.cookie_same_site,
            secure_suffix,
            domain_suffix
        );
        HeaderValue::from_str(&cookie_str).ok()
    }
}

impl Default for CsrfProtection {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> FromRequestParts<S> for CsrfProtection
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
            .get::<CsrfProtection>()
            .cloned()
            .unwrap_or_default())
    }
}

impl<S> FromRequestParts<S> for CsrfToken
where
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<CsrfToken>()
            .cloned()
            .ok_or_else(|| ApiError::forbidden().into_response())
    }
}

/// Axum middleware enforcing CSRF token validation.
pub async fn csrf_middleware(mut req: Request, next: Next) -> Response {
    let csrf = req
        .extensions()
        .get::<CsrfProtection>()
        .cloned()
        .unwrap_or_default();
    let method = req.method().clone();
    let is_safe = matches!(
        method,
        Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
    );

    let existing_cookie_token = csrf.extract_cookie_token(req.headers());

    if is_safe {
        let (token, should_set_cookie) = match existing_cookie_token {
            Some(tok) => (tok, false),
            None => (Uuid::new_v4().to_string(), true),
        };

        req.extensions_mut().insert(CsrfToken(token.clone()));
        let mut resp = next.run(req).await;

        if should_set_cookie {
            if let Some(cookie_val) = csrf.build_set_cookie_header(&token) {
                resp.headers_mut()
                    .append(HeaderName::from_static("set-cookie"), cookie_val);
            }
        }

        resp
    } else {
        // Mutating request (POST, PUT, PATCH, DELETE):
        // Require valid cookie AND matching token in request header
        let cookie_token = match existing_cookie_token {
            Some(tok) if !tok.is_empty() => tok,
            _ => {
                return crate::problem::ProblemDetails::new(StatusCode::FORBIDDEN, "Forbidden")
                    .r#type("https://syathir.dev/problems/csrf-missing-cookie")
                    .detail("CSRF cookie missing or invalid")
                    .extension("error", serde_json::json!("CSRF cookie missing or invalid"))
                    .into_response();
            }
        };

        let submitted_token = match csrf.extract_header_token(req.headers()) {
            Some(tok) if !tok.is_empty() => tok,
            _ => {
                return crate::problem::ProblemDetails::new(StatusCode::FORBIDDEN, "Forbidden")
                    .r#type("https://syathir.dev/problems/csrf-missing-token")
                    .detail("CSRF token missing from request header")
                    .extension("error", serde_json::json!("CSRF token missing from request header"))
                    .into_response();
            }
        };

        if !constant_time_eq(cookie_token.as_bytes(), submitted_token.as_bytes()) {
            return crate::problem::ProblemDetails::new(StatusCode::FORBIDDEN, "Forbidden")
                .r#type("https://syathir.dev/problems/csrf-mismatch")
                .detail("CSRF token mismatch")
                .extension("error", serde_json::json!("CSRF token mismatch"))
                .into_response();
        }

        req.extensions_mut().insert(CsrfToken(cookie_token));
        next.run(req).await
    }
}

/// Constant-time byte slice comparison to mitigate timing side-channel attacks.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    bool::from(a.ct_eq(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::middleware::from_fn;
    use axum::routing::{get, post};
    use axum::Router;
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_csrf_safe_get_sets_cookie() {
        let csrf = CsrfProtection::new();
        let app = Router::new()
            .route("/form", get(|| async { "form page" }))
            .layer(axum::Extension(csrf))
            .layer(from_fn(csrf_middleware));

        let req = Request::builder()
            .uri("/form")
            .method("GET")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let set_cookie = resp.headers().get("set-cookie").unwrap().to_str().unwrap();
        assert!(set_cookie.contains("_syathir_csrf="));
    }

    #[tokio::test]
    async fn test_csrf_post_without_token_is_forbidden() {
        let csrf = CsrfProtection::new();
        let app = Router::new()
            .route("/submit", post(|| async { "success" }))
            .layer(axum::Extension(csrf))
            .layer(from_fn(csrf_middleware));

        let req = Request::builder()
            .uri("/submit")
            .method("POST")
            .header("cookie", "_syathir_csrf=token123")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn test_csrf_post_with_matching_token_succeeds() {
        let csrf = CsrfProtection::new();
        let app = Router::new()
            .route("/submit", post(|| async { "success" }))
            .layer(axum::Extension(csrf))
            .layer(from_fn(csrf_middleware));

        let req = Request::builder()
            .uri("/submit")
            .method("POST")
            .header("cookie", "_syathir_csrf=valid_token_456")
            .header("x-csrf-token", "valid_token_456")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }
}
