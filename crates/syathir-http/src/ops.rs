//! Core runtime operational / actuator endpoints (`/_ops/ui`, `/_ops/info`, `/_ops/env`,
//! `/_ops/health`, `/_ops/routes`).
//!
//! This module exposes static/process-level runtime diagnostics and health probes via
//! [`ops_router`]. For live application operational controls (queue depth, DLQ retry,
//! circuit breakers, and feature flags), compose [`ops_router`] alongside
//! [`crate::ops_ui::ops_dashboard_router`] at a distinct sub-path so routes do not overlap:
//!
//! ```rust,ignore
//! use std::sync::Arc;
//! use syathir_http::{ops_dashboard_router, ops_router, OpsConfig, OpsDashboardConfig, Router};
//!
//! let ops_cfg = OpsConfig::new().with_bearer_token("secret");
//! let app = Router::new()
//!     .nest("/_ops", ops_router(ops_cfg.clone()))
//!     .nest(
//!         "/_ops/dashboard",
//!         ops_dashboard_router(OpsDashboardConfig::from_ops_config(&ops_cfg), provider),
//!     );
//! ```
//!
//! Both routers share the same constant-time SHA-256 bearer-token verification and
//! `Cache-Control: no-store` / `X-Content-Type-Options: nosniff` / `X-Frame-Options: DENY`
//! response security headers.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::health::{HealthCheckRegistry, HealthStatus};

/// Verifies `Authorization: Bearer <token>` against an optional expected token using
/// constant-time comparison over fixed 32-byte SHA-256 digests (preventing length timing leaks).
///
/// Both the expected token and the provided header token are trimmed before comparison.
/// Empty, whitespace-only, or `None` expected tokens fail closed (`false`).
pub(crate) fn verify_ops_bearer_token(headers: &HeaderMap, expected: Option<&str>) -> bool {
    let Some(expected) = expected.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(provided) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    // Compare fixed 32-byte SHA-256 digests in constant time to prevent length timing leaks.
    let provided_digest = Sha256::digest(provided.as_bytes());
    let expected_digest = Sha256::digest(expected.as_bytes());
    bool::from(provided_digest.as_slice().ct_eq(expected_digest.as_slice()))
}

/// Standard defensive response headers applied to all operational actuator and dashboard endpoints.
pub(crate) fn ops_security_headers() -> [(header::HeaderName, &'static str); 3] {
    [
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
    ]
}

/// Configuration for the runtime operational dashboard (`/_ops`).
#[derive(Clone)]
pub struct OpsConfig {
    /// Optional bearer token required on `Authorization: Bearer <token>` (recommended in production).
    pub bearer_token: Option<String>,
    /// Optional health registry exposed at `GET /health`.
    pub health: Option<Arc<HealthCheckRegistry>>,
    /// Optional static route summary exposed at `GET /routes`.
    pub routes: Arc<Vec<String>>,
    started_at: Instant,
}

impl Default for OpsConfig {
    fn default() -> Self {
        let token = std::env::var("OPS_TOKEN")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Self {
            bearer_token: token,
            health: None,
            routes: Arc::new(Vec::new()),
            started_at: Instant::now(),
        }
    }
}

impl OpsConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_bearer_token(mut self, token: impl Into<String>) -> Self {
        let trimmed = token.into().trim().to_string();
        self.bearer_token = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
        self
    }

    pub fn with_health(mut self, health: Arc<HealthCheckRegistry>) -> Self {
        self.health = Some(health);
        self
    }

    pub fn with_routes(mut self, routes: Vec<String>) -> Self {
        self.routes = Arc::new(routes);
        self
    }

    fn is_authorized(&self, headers: &HeaderMap) -> bool {
        let Some(ref expected) = self.bearer_token else {
            return std::env::var("APP_ENV").ok().is_some_and(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "local" | "development" | "dev" | "testing" | "test"
                )
            });
        };
        verify_ops_bearer_token(headers, Some(expected.as_str()))
    }
}

/// Returns `true` when an environment variable key likely contains sensitive credentials.
pub fn is_sensitive_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    [
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "_PASS",
        "_PWD",
        "_PW",
        "TOKEN",
        "_KEY",
        "API_KEY",
        "APP_KEY",
        "PREVIOUS_KEYS",
        "ACCESS_KEY",
        "MASTER_KEY",
        "SIGNING_KEY",
        "JWT_KEY",
        "ENCRYPTION_KEY",
        "ENCRYPTION",
        "STORAGE_KEY",
        "QUEUE_KEY",
        "SEARCH_KEY",
        "PRIVATE_KEY",
        "PRIVATE",
        "_CERT",
        "_PEM",
        "_SALT",
        "_HMAC",
        "_COOKIE",
        "_URI",
        "_URL",
        "_DSN",
        "AUTH",
        "CREDENTIAL",
        "AWS_SECRET",
    ]
    .iter()
    .any(|needle| upper.contains(needle))
}

/// Returns `true` when an environment variable value contains a URL authority with embedded
/// credentials (e.g., `scheme://user:pass@host` or `scheme://token@host`).
fn value_has_embedded_credentials(value: &str) -> bool {
    let mut rest = value;
    while let Some(idx) = rest.find("://") {
        let after_scheme = &rest[idx + 3..];
        let authority_end = after_scheme
            .find(['/', '?', '#', ',', ';', ' ', '\t', '\r', '\n'])
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..authority_end];
        if authority.contains('@') {
            return true;
        }
        rest = &after_scheme[authority_end..];
    }
    false
}

/// Build an Axum router with `/ui`, `/info`, `/env`, `/health`, and `/routes` core actuator
/// endpoints.
///
/// Mount alongside [`crate::ops_ui::ops_dashboard_router`] on a separate prefix (for example
/// `/_ops` and `/_ops/dashboard`) to expose both runtime actuator diagnostics and live
/// queue/DLQ/circuit-breaker operational controls without route overlap.
pub fn ops_router(config: OpsConfig) -> Router {
    Router::new()
        .route("/ui", get(ops_ui))
        .route("/info", get(ops_info))
        .route("/env", get(ops_env))
        .route("/health", get(ops_health))
        .route("/routes", get(ops_routes))
        .with_state(config)
}

async fn ops_ui() -> Response {
    (
        ops_security_headers(),
        Html(
            r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width,initial-scale=1" />
  <title>Syathir Runtime Ops</title>
  <style>
    body{font-family:system-ui,sans-serif;background:#090d16;color:#e2e8f0;margin:0;padding:24px}
    .bar{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap}
    .auth{display:flex;gap:8px;align-items:center}
    input{background:#020617;color:#e2e8f0;border:1px solid #334155;border-radius:8px;padding:8px 12px;font-size:13px}
    .grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(320px,1fr));gap:16px;margin-top:16px}
    .card{background:#111827;border:1px solid #1f2937;border-radius:12px;padding:16px}
    h1{margin:0;font-size:20px} h2{margin:0 0 10px;font-size:14px;color:#93c5fd;text-transform:uppercase}
    pre{background:#020617;border-radius:8px;padding:12px;overflow:auto;font-size:12px;max-height:320px}
    button{background:#4f46e5;color:#fff;border:0;border-radius:8px;padding:8px 14px;cursor:pointer;font-weight:600}
    button.secondary{background:#334155}
  </style>
</head>
<body>
  <div class="bar">
    <h1>Syathir Runtime Ops Dashboard</h1>
    <div class="auth">
      <input id="ops-token" type="password" placeholder="OPS_TOKEN (Bearer)" autocomplete="off" />
      <button onclick="saveToken()">Set Token</button>
      <button class="secondary" onclick="clearToken()">Clear</button>
      <button onclick="refreshAll()">Refresh</button>
    </div>
  </div>
  <div class="grid">
    <div class="card"><h2>Runtime Info</h2><pre id="info">Loading...</pre></div>
    <div class="card"><h2>Health</h2><pre id="health">Loading...</pre></div>
    <div class="card"><h2>Routes</h2><pre id="routes">Loading...</pre></div>
    <div class="card"><h2>Redacted Environment</h2><pre id="env">Loading...</pre></div>
  </div>
  <script>
    function authHeaders() {
      const tok = sessionStorage.getItem('syathir_ops_token');
      return tok ? { 'Authorization': 'Bearer ' + tok } : {};
    }
    function saveToken() {
      const input = document.getElementById('ops-token');
      const val = (input.value || '').trim();
      if (val) { sessionStorage.setItem('syathir_ops_token', val); input.value = ''; }
      refreshAll();
    }
    function clearToken() {
      sessionStorage.removeItem('syathir_ops_token');
      refreshAll();
    }
    async function load(ep, el){
      try {
        const base = location.pathname.replace(/\/ui\/?$/, '');
        const r = await fetch(base + '/' + ep, { credentials: 'same-origin', headers: authHeaders() });
        if (r.status === 401) {
          document.getElementById(el).textContent = '401 Unauthorized — enter OPS_TOKEN above and click Set Token.';
          return;
        }
        document.getElementById(el).textContent = JSON.stringify(await r.json(), null, 2);
      } catch(e) { document.getElementById(el).textContent = String(e); }
    }
    function refreshAll(){ load('info','info'); load('health','health'); load('routes','routes'); load('env','env'); }
    refreshAll();
  </script>
</body>
</html>"#,
        ),
    )
        .into_response()
}

async fn ops_info(State(cfg): State<OpsConfig>, headers: HeaderMap) -> Response {
    if !cfg.is_authorized(&headers) {
        return (StatusCode::UNAUTHORIZED, ops_security_headers()).into_response();
    }
    (
        ops_security_headers(),
        Json(json!({
            "framework": "Syathir",
            "version": syathir_core::VERSION,
            "env": syathir_core::env_or("APP_ENV", "local"),
            "pid": std::process::id(),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "uptime_secs": cfg.started_at.elapsed().as_secs(),
        })),
    )
        .into_response()
}

async fn ops_env(State(cfg): State<OpsConfig>, headers: HeaderMap) -> Response {
    if !cfg.is_authorized(&headers) {
        return (StatusCode::UNAUTHORIZED, ops_security_headers()).into_response();
    }
    let mut vars: BTreeMap<String, Value> = BTreeMap::new();
    for (k, v) in std::env::vars() {
        let relevant = k.starts_with("APP_")
            || k.starts_with("DB_")
            || k.starts_with("DATABASE_")
            || k.starts_with("REDIS_")
            || k.starts_with("CACHE_")
            || k.starts_with("QUEUE_")
            || k.starts_with("LOG_")
            || k.starts_with("CSRF_")
            || k.starts_with("CORS_")
            || k.starts_with("AUTH_")
            || k.starts_with("RBAC_")
            || k.starts_with("MAIL_")
            || k.starts_with("STORAGE_")
            || k.starts_with("SEARCH_");
        if !relevant {
            continue;
        }
        if is_sensitive_env_key(&k) || value_has_embedded_credentials(&v) {
            vars.insert(k, json!("***REDACTED***"));
        } else {
            vars.insert(k, json!(v));
        }
    }
    (ops_security_headers(), Json(json!({ "env": vars }))).into_response()
}

async fn ops_health(State(cfg): State<OpsConfig>, headers: HeaderMap) -> Response {
    if !cfg.is_authorized(&headers) {
        return (StatusCode::UNAUTHORIZED, ops_security_headers()).into_response();
    }
    if let Some(ref registry) = cfg.health {
        let report = registry.evaluate().await;
        let status = match report.status {
            HealthStatus::Down => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::OK,
        };
        return (status, ops_security_headers(), Json(report)).into_response();
    }
    (
        ops_security_headers(),
        Json(json!({ "status": "ok", "components": [] })),
    )
        .into_response()
}

async fn ops_routes(State(cfg): State<OpsConfig>, headers: HeaderMap) -> Response {
    if !cfg.is_authorized(&headers) {
        return (StatusCode::UNAUTHORIZED, ops_security_headers()).into_response();
    }
    (
        ops_security_headers(),
        Json(json!({
            "count": cfg.routes.len(),
            "routes": *cfg.routes,
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    #[test]
    fn sensitive_env_keys_are_redacted() {
        assert!(is_sensitive_env_key("APP_KEY"));
        assert!(is_sensitive_env_key("DATABASE_URL"));
        assert!(is_sensitive_env_key("DATABASE_URI"));
        assert!(is_sensitive_env_key("CUSTOM_KEY"));
        assert!(is_sensitive_env_key("SERVICE_PW"));
        assert!(is_sensitive_env_key("TLS_CERT"));
        assert!(is_sensitive_env_key("TLS_PEM"));
        assert!(is_sensitive_env_key("HASH_SALT"));
        assert!(is_sensitive_env_key("WEBHOOK_HMAC"));
        assert!(is_sensitive_env_key("SESSION_COOKIE"));
        assert!(is_sensitive_env_key("REDIS_PASSWORD"));
        assert!(is_sensitive_env_key("MAIL_PWD"));
        assert!(is_sensitive_env_key("MAIL_PASS"));
        assert!(is_sensitive_env_key("SENTRY_DSN"));
        assert!(is_sensitive_env_key("CLOUD_CREDENTIALS"));
        assert!(is_sensitive_env_key("OPS_TOKEN"));
        assert!(!is_sensitive_env_key("APP_PORT"));
        assert!(!is_sensitive_env_key("LOG_LEVEL"));
    }

    #[test]
    fn embedded_credential_values_are_detected() {
        assert!(value_has_embedded_credentials(
            "postgres://alice:s3cr3t@db.internal:5432/app"
        ));
        assert!(value_has_embedded_credentials("redis://:pw@cache:6379/0"));
        assert!(value_has_embedded_credentials(
            "https://token@api.example.com/v1"
        ));
        assert!(value_has_embedded_credentials(
            "https://ok.example.com,https://u:p@bad.example.com/x"
        ));
        assert!(!value_has_embedded_credentials(
            "https://example.com/@alice"
        ));
        assert!(!value_has_embedded_credentials(
            "https://example.com/search?email=a@b.com"
        ));
        assert!(!value_has_embedded_credentials("info"));
    }

    #[test]
    fn empty_or_whitespace_bearer_token_is_rejected() {
        assert!(OpsConfig::new()
            .with_bearer_token("")
            .bearer_token
            .is_none());
        assert!(OpsConfig::new()
            .with_bearer_token("   \t  ")
            .bearer_token
            .is_none());

        let mut blank_expected = OpsConfig::new();
        blank_expected.bearer_token = Some("   ".to_string());
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, "Bearer    ".parse().unwrap());
        assert!(!blank_expected.is_authorized(&headers));

        let mut empty_expected = OpsConfig::new();
        empty_expected.bearer_token = Some(String::new());
        let mut empty_headers = HeaderMap::new();
        empty_headers.insert(header::AUTHORIZATION, "Bearer ".parse().unwrap());
        assert!(!empty_expected.is_authorized(&empty_headers));

        let valid = OpsConfig::new().with_bearer_token("  ops-valid  ");
        assert_eq!(valid.bearer_token.as_deref(), Some("ops-valid"));
        assert!(!valid.is_authorized(&empty_headers));
        let mut ok_headers = HeaderMap::new();
        ok_headers.insert(header::AUTHORIZATION, "Bearer ops-valid".parse().unwrap());
        assert!(valid.is_authorized(&ok_headers));
    }

    fn assert_ops_security_headers(headers: &HeaderMap) {
        assert_eq!(headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
        assert_eq!(
            headers.get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
            "nosniff"
        );
        assert_eq!(headers.get(header::X_FRAME_OPTIONS).unwrap(), "DENY");
    }

    #[test]
    fn verify_ops_bearer_token_handles_trimming_missing_and_mismatches() {
        let empty = HeaderMap::new();
        assert!(!verify_ops_bearer_token(&empty, None));
        assert!(!verify_ops_bearer_token(&empty, Some("")));
        assert!(!verify_ops_bearer_token(&empty, Some("   \t\n ")));
        assert!(!verify_ops_bearer_token(&empty, Some("secret-token")));

        let mut basic = HeaderMap::new();
        basic.insert(header::AUTHORIZATION, "Basic secret-token".parse().unwrap());
        assert!(!verify_ops_bearer_token(&basic, Some("secret-token")));

        let mut blank_bearer = HeaderMap::new();
        blank_bearer.insert(header::AUTHORIZATION, "Bearer    ".parse().unwrap());
        assert!(!verify_ops_bearer_token(
            &blank_bearer,
            Some("secret-token")
        ));

        // Trimmed env/config token and trimmed header token match.
        let mut padded_header = HeaderMap::new();
        padded_header.insert(
            header::AUTHORIZATION,
            "Bearer   secret-token  ".parse().unwrap(),
        );
        assert!(verify_ops_bearer_token(
            &padded_header,
            Some("  secret-token\n")
        ));

        // Same-length and different-length mismatches fail closed.
        let mut same_len_wrong = HeaderMap::new();
        same_len_wrong.insert(
            header::AUTHORIZATION,
            "Bearer secret-tokem".parse().unwrap(),
        );
        assert!(!verify_ops_bearer_token(
            &same_len_wrong,
            Some("secret-token")
        ));

        let mut diff_len_wrong = HeaderMap::new();
        diff_len_wrong.insert(header::AUTHORIZATION, "Bearer short".parse().unwrap());
        assert!(!verify_ops_bearer_token(
            &diff_len_wrong,
            Some("secret-token")
        ));
    }

    #[tokio::test]
    async fn ops_router_enforces_bearer_token_and_returns_security_headers() {
        let router = ops_router(
            OpsConfig::new()
                .with_bearer_token("  ops-secret-123\n")
                .with_routes(vec!["GET /health".into(), "POST /auth/login".into()]),
        );

        let ui_res = router
            .clone()
            .oneshot(Request::builder().uri("/ui").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(ui_res.status(), StatusCode::OK);
        assert_ops_security_headers(ui_res.headers());
        let ui_body = axum::body::to_bytes(ui_res.into_body(), 64 * 1024)
            .await
            .unwrap();
        let ui_html = String::from_utf8_lossy(&ui_body);
        assert!(ui_html.contains("Syathir Runtime Ops Dashboard"));
        assert!(!ui_html.contains("ops-secret-123"));

        let unauth = router
            .clone()
            .oneshot(Request::builder().uri("/info").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
        assert_ops_security_headers(unauth.headers());

        let wrong_tok = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/env")
                    .header(header::AUTHORIZATION, "Bearer ops-secret-124")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wrong_tok.status(), StatusCode::UNAUTHORIZED);
        assert_ops_security_headers(wrong_tok.headers());

        let ok_info = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/info")
                    .header(header::AUTHORIZATION, "Bearer ops-secret-123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_info.status(), StatusCode::OK);
        assert_ops_security_headers(ok_info.headers());

        let ok_res = router
            .oneshot(
                Request::builder()
                    .uri("/routes")
                    .header(header::AUTHORIZATION, "Bearer ops-secret-123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_res.status(), StatusCode::OK);
        assert_ops_security_headers(ok_res.headers());
    }
}
