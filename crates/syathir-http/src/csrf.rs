use std::sync::Arc;

use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use uuid::Uuid;

use crate::response::ApiError;

type HmacSha256 = Hmac<Sha256>;

/// Configuration options for `CsrfConfig` in csrf.
#[derive(Debug, Clone)]
pub struct CsrfConfig {
    pub cookie_name: String,

    pub header_name: String,

    pub cookie_secure: bool,

    pub cookie_path: String,

    pub cookie_same_site: String,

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
    pub fn from_env() -> Self {
        let is_prod = syathir_core::is_production_like();
        Self {
            cookie_name: syathir_core::env_or("CSRF_COOKIE_NAME", DEFAULT_CSRF_COOKIE_NAME),
            header_name: syathir_core::env_or("CSRF_HEADER_NAME", DEFAULT_CSRF_HEADER_NAME),
            cookie_secure: is_prod,
            cookie_path: syathir_core::env_or("CSRF_COOKIE_PATH", DEFAULT_CSRF_COOKIE_PATH),
            cookie_same_site: syathir_core::env_or(
                "CSRF_COOKIE_SAME_SITE",
                DEFAULT_CSRF_COOKIE_SAME_SITE,
            ),
            cookie_domain: std::env::var("CSRF_COOKIE_DOMAIN")
                .ok()
                .filter(|s| !s.trim().is_empty()),
        }
    }

    pub fn secure(mut self, secure: bool) -> Self {
        self.cookie_secure = secure;
        self
    }
}

/// `CsrfToken` type for csrf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsrfToken(pub String);

impl std::ops::Deref for CsrfToken {
    type Target = str;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// `CsrfProtection` type for csrf.
#[derive(Clone)]
pub struct CsrfProtection {
    config: Arc<CsrfConfig>,
    key_ring: Option<Arc<syathir_core::DomainKeyRing>>,
}

fn ephemeral_dev_csrf_key() -> &'static str {
    static EPHEMERAL_KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    EPHEMERAL_KEY.get_or_init(|| {
        let mut bytes = [0u8; 32];
        if let Err(e) = getrandom::fill(&mut bytes) {
            tracing::error!(error = %e, "OS CSPRNG unavailable for ephemeral dev CSRF key");
            let u1 = Uuid::new_v4();
            let u2 = Uuid::new_v4();
            bytes[..16].copy_from_slice(u1.as_bytes());
            bytes[16..].copy_from_slice(u2.as_bytes());
        }
        hex::encode(bytes)
    })
}

impl CsrfProtection {
    pub fn new() -> Self {
        Self::with_config(CsrfConfig::from_env())
    }

    pub fn with_config(config: CsrfConfig) -> Self {
        let key_ring = match syathir_core::DomainKeyRing::resolve(
            syathir_core::KeyDomain::Auth,
            ephemeral_dev_csrf_key(),
        ) {
            Ok(ring) => Some(Arc::new(ring)),
            Err(e) => {
                if syathir_core::is_production_like() {
                    tracing::error!(
                        error = %e,
                        "CSRF DomainKeyRing::resolve failed in production; ensure APP_KEY is set — CSRF verification will fail closed"
                    );
                }
                None
            }
        };
        Self {
            config: Arc::new(config),
            key_ring,
        }
    }

    pub fn config(&self) -> &CsrfConfig {
        &self.config
    }

    /// Generates an HMAC-SHA256 signed CSRF token in `<uuid>.<hmac_hex>` format.
    pub fn generate_token(&self) -> String {
        let nonce = Uuid::new_v4().to_string();
        let Some(ref ring) = self.key_ring else {
            return nonce;
        };
        let sig = sign_csrf_nonce(ring.primary_bytes(), &nonce);
        format!("{nonce}.{sig}")
    }

    /// Verifies that `token` carries a valid `<nonce>.<hmac_hex>` HMAC-SHA256 signature
    /// under any active or rotated key in the keyring.
    pub fn verify_token(&self, token: &str) -> bool {
        let Some(ref ring) = self.key_ring else {
            return false;
        };
        let Some((nonce, sig_hex)) = token.split_once('.') else {
            return false;
        };
        if nonce.is_empty() || sig_hex.is_empty() {
            return false;
        }
        let Ok(sig_bytes) = hex::decode(sig_hex) else {
            return false;
        };
        for key in ring.all_keys() {
            if let Ok(mut mac) = HmacSha256::new_from_slice(key) {
                mac.update(b"csrf:");
                mac.update(nonce.as_bytes());
                if mac.verify_slice(&sig_bytes).is_ok() {
                    return true;
                }
            }
        }
        false
    }

    fn extract_cookie_token(&self, headers: &HeaderMap) -> Option<String> {
        crate::security::extract_cookie_value(headers, &self.config.cookie_name)
    }

    fn extract_header_token(&self, headers: &HeaderMap) -> Option<String> {
        if let Some(val) = headers.get(&self.config.header_name) {
            if let Ok(s) = val.to_str() {
                return Some(s.trim().to_string());
            }
        }

        if self
            .config
            .header_name
            .eq_ignore_ascii_case(DEFAULT_CSRF_HEADER_NAME)
        {
            for candidate in &["csrf-token", "xsrf-token", "x-xsrf-token", "x-csrf-token"] {
                if let Some(val) = headers.get(*candidate) {
                    if let Ok(s) = val.to_str() {
                        return Some(s.trim().to_string());
                    }
                }
            }
        }
        None
    }

    fn build_set_cookie_header(&self, token: &str) -> Option<HeaderValue> {
        let is_host_prefix = self.config.cookie_name.starts_with("__Host-");
        let is_secure_prefix = self.config.cookie_name.starts_with("__Secure-");
        let path = if is_host_prefix {
            "/"
        } else {
            self.config.cookie_path.as_str()
        };
        let secure = self.config.cookie_secure
            || syathir_core::is_production_like()
            || self.config.cookie_same_site.eq_ignore_ascii_case("none")
            || is_host_prefix
            || is_secure_prefix;
        let secure_suffix = if secure { "; Secure" } else { "" };
        let domain_suffix = if !is_host_prefix {
            if let Some(ref d) = self.config.cookie_domain {
                format!("; Domain={d}")
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        let cookie_str = format!(
            "{}={}; Path={}; SameSite={}{}{}",
            self.config.cookie_name,
            token,
            path,
            self.config.cookie_same_site,
            secure_suffix,
            domain_suffix
        );
        HeaderValue::from_str(&cookie_str).ok()
    }
}

fn sign_csrf_nonce(key: &[u8], nonce: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC-SHA256 accepts keys of any length");
    mac.update(b"csrf:");
    mac.update(nonce.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

impl Default for CsrfProtection {
    fn default() -> Self {
        Self::new()
    }
}

fn default_csrf_protection() -> CsrfProtection {
    static DEFAULT: std::sync::OnceLock<CsrfProtection> = std::sync::OnceLock::new();
    DEFAULT.get_or_init(CsrfProtection::new).clone()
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
            .get::<Self>()
            .cloned()
            .unwrap_or_else(default_csrf_protection))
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
            .get::<Self>()
            .cloned()
            .ok_or_else(|| ApiError::forbidden().into_response())
    }
}

pub async fn csrf_middleware(mut req: Request, next: Next) -> Response {
    let csrf = req
        .extensions()
        .get::<CsrfProtection>()
        .cloned()
        .unwrap_or_else(default_csrf_protection);
    let method = req.method().clone();
    let is_safe = matches!(
        method,
        Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
    );

    let existing_cookie_token = csrf.extract_cookie_token(req.headers());

    if is_safe {
        let (token, should_set_cookie) = match existing_cookie_token {
            Some(tok) if csrf.verify_token(&tok) => (tok, false),
            _ => (csrf.generate_token(), true),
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
        if let Some(origin) = req
            .headers()
            .get(axum::http::header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if origin.eq_ignore_ascii_case("null") {
                return crate::problem::ProblemDetails::new(StatusCode::FORBIDDEN, "Forbidden")
                    .r#type(syathir_core::problem_type_uri("csrf-origin-mismatch"))
                    .detail("CSRF null origin rejected")
                    .with_api_envelope()
                    .extension("error", serde_json::json!("CSRF origin mismatch"))
                    .into_response();
            }
            let app_state = req.extensions().get::<Arc<syathir_core::AppState>>();
            let origin_lower = origin.to_ascii_lowercase();
            let (origin_is_https, origin_after_scheme) = if origin_lower.starts_with("https://") {
                (true, Some(&origin[8..]))
            } else if origin_lower.starts_with("http://") {
                (false, Some(&origin[7..]))
            } else {
                (false, None)
            };
            let peer_is_trusted = req
                .extensions()
                .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
                .is_some_and(|ci| {
                    if let Some(state) = app_state {
                        syathir_core::proxy::is_trusted_proxy(
                            &ci.0.ip(),
                            &state.app_config.server.trusted_proxies,
                        )
                    } else {
                        let trusted = syathir_core::config::parse_trusted_proxies_from_env();
                        syathir_core::proxy::is_trusted_proxy(&ci.0.ip(), &trusted)
                    }
                });
            let req_is_https = csrf.config.cookie_secure
                || req.uri().scheme_str() == Some("https")
                || (peer_is_trusted
                    && req
                        .headers()
                        .get("x-forwarded-proto")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|p| p.split(',').next())
                        .is_some_and(|p| p.trim().eq_ignore_ascii_case("https")));
            let scheme_downgrade = req_is_https && !origin_is_https;
            let origin_host = origin_after_scheme
                .and_then(|rest| rest.split('/').next())
                .unwrap_or("");
            let host_matches = !scheme_downgrade
                && !origin_host.is_empty()
                && req
                    .headers()
                    .get(axum::http::header::HOST)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|h| h.trim().eq_ignore_ascii_case(origin_host));
            let allowed_cors = if let Some(state) = app_state {
                state
                    .app_config
                    .cors
                    .allowed_origins
                    .iter()
                    .map(String::as_str)
                    .map(str::trim)
                    .any(|pat| {
                        !pat.is_empty()
                            && pat != "*"
                            && crate::app::origin_matches_pattern(origin, pat)
                    })
            } else {
                std::env::var("CORS_ALLOWED_ORIGINS")
                    .ok()
                    .is_some_and(|raw| {
                        raw.split(',').map(str::trim).any(|pat| {
                            !pat.is_empty()
                                && pat != "*"
                                && crate::app::origin_matches_pattern(origin, pat)
                        })
                    })
            };
            if !host_matches && !allowed_cors {
                return crate::problem::ProblemDetails::new(StatusCode::FORBIDDEN, "Forbidden")
                    .r#type(syathir_core::problem_type_uri("csrf-origin-mismatch"))
                    .detail("CSRF origin mismatch")
                    .with_api_envelope()
                    .extension("error", serde_json::json!("CSRF origin mismatch"))
                    .into_response();
            }
        }

        let cookie_token = match existing_cookie_token {
            Some(tok) if !tok.is_empty() => tok,
            _ => {
                return crate::problem::ProblemDetails::new(StatusCode::FORBIDDEN, "Forbidden")
                    .r#type(syathir_core::problem_type_uri("csrf-missing-cookie"))
                    .detail("CSRF cookie missing or invalid")
                    .with_api_envelope()
                    .extension("error", serde_json::json!("CSRF cookie missing or invalid"))
                    .into_response();
            }
        };

        let submitted_token = match csrf.extract_header_token(req.headers()) {
            Some(tok) if !tok.is_empty() => tok,
            _ => {
                return crate::problem::ProblemDetails::new(StatusCode::FORBIDDEN, "Forbidden")
                    .r#type(syathir_core::problem_type_uri("csrf-missing-token"))
                    .detail("CSRF token missing from request header")
                    .with_api_envelope()
                    .extension(
                        "error",
                        serde_json::json!("CSRF token missing from request header"),
                    )
                    .into_response();
            }
        };

        if !syathir_core::proxy::constant_time_eq_bytes(
            cookie_token.as_bytes(),
            submitted_token.as_bytes(),
        ) {
            return crate::problem::ProblemDetails::new(StatusCode::FORBIDDEN, "Forbidden")
                .r#type(syathir_core::problem_type_uri("csrf-mismatch"))
                .detail("CSRF token mismatch")
                .with_api_envelope()
                .extension("error", serde_json::json!("CSRF token mismatch"))
                .into_response();
        }

        if !csrf.verify_token(&cookie_token) {
            return crate::problem::ProblemDetails::new(StatusCode::FORBIDDEN, "Forbidden")
                .r#type(syathir_core::problem_type_uri("csrf-invalid-signature"))
                .detail("CSRF token signature is invalid")
                .with_api_envelope()
                .extension(
                    "error",
                    serde_json::json!("CSRF token signature is invalid"),
                )
                .into_response();
        }

        req.extensions_mut().insert(CsrfToken(cookie_token));
        next.run(req).await
    }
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
        let token = csrf.generate_token();
        let app = Router::new()
            .route("/submit", post(|| async { "success" }))
            .layer(axum::Extension(csrf))
            .layer(from_fn(csrf_middleware));

        let req = Request::builder()
            .uri("/submit")
            .method("POST")
            .header("cookie", format!("_syathir_csrf={token}"))
            .header("x-csrf-token", token)
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_csrf_post_with_forged_unsigned_matching_token_is_forbidden() {
        let csrf = CsrfProtection::new();
        let app = Router::new()
            .route("/submit", post(|| async { "success" }))
            .layer(axum::Extension(csrf))
            .layer(from_fn(csrf_middleware));

        let req = Request::builder()
            .uri("/submit")
            .method("POST")
            .header("cookie", "_syathir_csrf=forged_unsigned_uuid")
            .header("x-csrf-token", "forged_unsigned_uuid")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn test_csrf_uses_app_state_cors_patterns_and_rejects_wildcard_star() {
        let csrf = CsrfProtection::new();
        let token = csrf.generate_token();

        let mut cfg = syathir_core::AppConfig::default();
        cfg.cors.allowed_origins =
            vec!["*".to_string(), "https://*.trusted.example.com".to_string()];
        let state = Arc::new(syathir_core::AppState::new(cfg));

        let app = Router::new()
            .route("/submit", post(|| async { "success" }))
            .layer(from_fn(csrf_middleware))
            .layer(axum::Extension(csrf))
            .layer(axum::Extension(state));

        // Subdomain pattern in AppState should be allowed.
        let allowed_req = Request::builder()
            .uri("/submit")
            .method("POST")
            .header("host", "api.example.com")
            .header("origin", "https://app.trusted.example.com")
            .header("cookie", format!("_syathir_csrf={token}"))
            .header("x-csrf-token", &token)
            .body(Body::empty())
            .unwrap();
        let allowed_resp = app.clone().oneshot(allowed_req).await.unwrap();
        assert_eq!(allowed_resp.status(), StatusCode::OK);

        // Bare "*" in AppState must NOT allow arbitrary origins.
        let denied_req = Request::builder()
            .uri("/submit")
            .method("POST")
            .header("host", "api.example.com")
            .header("origin", "https://evil.example.net")
            .header("cookie", format!("_syathir_csrf={token}"))
            .header("x-csrf-token", &token)
            .body(Body::empty())
            .unwrap();
        let denied_resp = app.oneshot(denied_req).await.unwrap();
        assert_eq!(denied_resp.status(), StatusCode::FORBIDDEN);
    }

    #[test]
    fn test_ephemeral_dev_csrf_key_is_csprng_and_stable_per_process() {
        let k1 = ephemeral_dev_csrf_key();
        let k2 = ephemeral_dev_csrf_key();
        assert_eq!(k1, k2);
        assert_eq!(k1.len(), 64);
        assert_ne!(k1, "syathir-dev-csrf-key");
        assert!(k1.bytes().any(|b| b != b'0'));
    }
}
