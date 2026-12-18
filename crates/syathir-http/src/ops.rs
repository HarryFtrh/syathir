//! Runtime operational / actuator endpoints (`/_ops/info`, `/_ops/env`, `/_ops/health`, `/_ops/routes`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use subtle::ConstantTimeEq;

use crate::health::{HealthCheckRegistry, HealthStatus};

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
        self.bearer_token = Some(token.into());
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
            let env = syathir_core::env_or("APP_ENV", "local").to_ascii_lowercase();
            let is_prod_like = syathir_core::is_production()
                || matches!(env.as_str(), "staging" | "stage");
            return !is_prod_like;
        };
        let Some(raw) = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
        else {
            return false;
        };
        let a = raw.trim().as_bytes();
        let b = expected.as_bytes();
        a.len() == b.len() && bool::from(a.ct_eq(b))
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
        "TOKEN",
        "API_KEY",
        "APP_KEY",
        "ACCESS_KEY",
        "MASTER_KEY",
        "SIGNING_KEY",
        "JWT_KEY",
        "ENCRYPTION_KEY",
        "PRIVATE_KEY",
        "PRIVATE",
        "_URL",
        "_DSN",
        "AUTH",
        "CREDENTIAL",
        "AWS_SECRET",
    ]
    .iter()
    .any(|needle| upper.contains(needle))
}

/// Build an Axum router with `/ui`, `/info`, `/env`, `/health`, and `/routes` operational endpoints.
pub fn ops_router(config: OpsConfig) -> Router {
    Router::new()
        .route("/ui", get(ops_ui))
        .route("/info", get(ops_info))
        .route("/env", get(ops_env))
        .route("/health", get(ops_health))
        .route("/routes", get(ops_routes))
        .with_state(config)
}

async fn ops_ui(State(cfg): State<OpsConfig>, headers: HeaderMap) -> Response {
    if !cfg.is_authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Html(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width,initial-scale=1" />
  <title>Syathir Runtime Ops</title>
  <style>
    body{font-family:system-ui,sans-serif;background:#090d16;color:#e2e8f0;margin:0;padding:24px}
    .grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(320px,1fr));gap:16px;margin-top:16px}
    .card{background:#111827;border:1px solid #1f2937;border-radius:12px;padding:16px}
    h1{margin:0;font-size:20px} h2{margin:0 0 10px;font-size:14px;color:#93c5fd;text-transform:uppercase}
    pre{background:#020617;border-radius:8px;padding:12px;overflow:auto;font-size:12px;max-height:320px}
    button{background:#4f46e5;color:#fff;border:0;border-radius:8px;padding:8px 14px;cursor:pointer;font-weight:600}
  </style>
</head>
<body>
  <div style="display:flex;justify-content:space-between;align-items:center">
    <h1>Syathir Runtime Ops Dashboard</h1>
    <button onclick="refreshAll()">Refresh</button>
  </div>
  <div class="grid">
    <div class="card"><h2>Runtime Info</h2><pre id="info">Loading...</pre></div>
    <div class="card"><h2>Health</h2><pre id="health">Loading...</pre></div>
    <div class="card"><h2>Routes</h2><pre id="routes">Loading...</pre></div>
    <div class="card"><h2>Redacted Environment</h2><pre id="env">Loading...</pre></div>
  </div>
  <script>
    async function load(ep, el){
      try {
        const base = location.pathname.replace(/\/ui\/?$/, '');
        const r = await fetch(base + '/' + ep, { credentials: 'same-origin' });
        document.getElementById(el).textContent = JSON.stringify(await r.json(), null, 2);
      } catch(e) { document.getElementById(el).textContent = String(e); }
    }
    function refreshAll(){ load('info','info'); load('health','health'); load('routes','routes'); load('env','env'); }
    refreshAll();
  </script>
</body>
</html>"#,
    )
    .into_response()
}

async fn ops_info(State(cfg): State<OpsConfig>, headers: HeaderMap) -> Response {
    if !cfg.is_authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(json!({
        "framework": "Syathir",
        "version": syathir_core::VERSION,
        "env": syathir_core::env_or("APP_ENV", "local"),
        "pid": std::process::id(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "uptime_secs": cfg.started_at.elapsed().as_secs(),
    }))
    .into_response()
}

async fn ops_env(State(cfg): State<OpsConfig>, headers: HeaderMap) -> Response {
    if !cfg.is_authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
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
        if is_sensitive_env_key(&k) {
            vars.insert(k, json!("***REDACTED***"));
        } else {
            vars.insert(k, json!(v));
        }
    }
    Json(json!({ "env": vars })).into_response()
}

async fn ops_health(State(cfg): State<OpsConfig>, headers: HeaderMap) -> Response {
    if !cfg.is_authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Some(ref registry) = cfg.health {
        let report = registry.evaluate().await;
        let status = match report.status {
            HealthStatus::Down => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::OK,
        };
        return (status, Json(report)).into_response();
    }
    Json(json!({ "status": "ok", "components": [] })).into_response()
}

async fn ops_routes(State(cfg): State<OpsConfig>, headers: HeaderMap) -> Response {
    if !cfg.is_authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(json!({
        "count": cfg.routes.len(),
        "routes": *cfg.routes,
    }))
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
        assert!(is_sensitive_env_key("REDIS_PASSWORD"));
        assert!(is_sensitive_env_key("OPS_TOKEN"));
        assert!(!is_sensitive_env_key("APP_PORT"));
        assert!(!is_sensitive_env_key("LOG_LEVEL"));
    }

    #[tokio::test]
    async fn ops_router_enforces_bearer_token_and_returns_info() {
        let router = ops_router(
            OpsConfig::new()
                .with_bearer_token("ops-secret-123")
                .with_routes(vec!["GET /health".into(), "POST /auth/login".into()]),
        );

        let unauth = router
            .clone()
            .oneshot(Request::builder().uri("/info").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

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
    }
}
