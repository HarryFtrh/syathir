use axum::{
    body::Body,
    extract::Request,
    http::{header, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Request or input payload `MaintenancePayload` for maintenance.
#[derive(Clone, Serialize, Deserialize)]
pub struct MaintenancePayload {
    pub time: u64,

    pub message: String,

    pub retry: Option<u64>,

    pub secret: Option<String>,
}

impl std::fmt::Debug for MaintenancePayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MaintenancePayload")
            .field("time", &self.time)
            .field("message", &self.message)
            .field("retry", &self.retry)
            .field("secret", &self.secret.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Configuration options for `MaintenanceConfig` in maintenance.
#[derive(Clone, Debug)]
pub struct MaintenanceConfig {
    pub down_file: PathBuf,
    pub bypass_cookie_name: String,
    pub bypass_headers: Vec<String>,
    pub bypass_paths: Vec<String>,
}

impl Default for MaintenanceConfig {
    fn default() -> Self {
        Self {
            down_file: PathBuf::from("storage/down.json"),
            bypass_cookie_name: "syathir_maintenance_bypass".to_string(),
            bypass_headers: vec![
                "X-Maintenance-Bypass".to_string(),
                "Syathir-Bypass".to_string(),
                "X-Syathir-Bypass".to_string(),
            ],
            bypass_paths: vec![
                "/health".to_string(),
                "/healthz".to_string(),
                "/live".to_string(),
                "/health/live".to_string(),
                "/ready".to_string(),
                "/readyz".to_string(),
                "/health/ready".to_string(),
            ],
        }
    }
}

impl MaintenanceConfig {
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(p) = std::env::var("MAINTENANCE_DOWN_FILE") {
            let trimmed = p.trim();
            if !trimmed.is_empty() {
                cfg.down_file = PathBuf::from(trimmed);
                return cfg;
            }
        }
        if let Ok(root) = std::env::var("STORAGE_ROOT") {
            let trimmed = root.trim();
            if !trimmed.is_empty() {
                cfg.down_file = PathBuf::from(trimmed).join("down.json");
            }
        }
        cfg
    }

    pub fn new(down_file: impl Into<PathBuf>) -> Self {
        Self {
            down_file: down_file.into(),
            ..Self::default()
        }
    }

    pub fn with_cookie_name(mut self, name: impl Into<String>) -> Self {
        self.bypass_cookie_name = name.into();
        self
    }

    pub fn with_bypass_headers<I, S>(mut self, headers: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.bypass_headers = headers.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_bypass_paths<I, S>(mut self, paths: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.bypass_paths = paths.into_iter().map(Into::into).collect();
        self
    }
}

async fn read_down_file(down_file: &std::path::Path) -> (bool, Option<MaintenancePayload>) {
    let exists = tokio::fs::try_exists(down_file).await.unwrap_or(false);
    let parsed = if exists {
        tokio::fs::read_to_string(down_file)
            .await
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
    } else {
        None
    };
    (exists, parsed)
}

async fn load_maintenance_state(down_file: &PathBuf) -> (bool, Option<MaintenancePayload>) {
    let cache_ms = syathir_core::env_parse(
        "MAINTENANCE_CACHE_MS",
        if syathir_core::is_production_like() {
            500u64
        } else {
            0u64
        },
    )
    .unwrap_or(0);

    if cache_ms == 0 {
        return read_down_file(down_file).await;
    }

    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    type CacheEntry = (Instant, bool, Option<MaintenancePayload>);
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CacheEntry>>> = OnceLock::new();
    let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let ttl = Duration::from_millis(cache_ms);
    let cached = map
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(down_file)
        .filter(|(ts, _, _)| ts.elapsed() < ttl)
        .map(|(_, down, payload)| (*down, payload.clone()));
    if let Some(hit) = cached {
        return hit;
    }
    let (exists, parsed) = read_down_file(down_file).await;
    map.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(down_file.clone(), (Instant::now(), exists, parsed.clone()));
    (exists, parsed)
}

async fn handle_bypass_post(config: &MaintenanceConfig, secret: &str, req: Request) -> Response {
    let mut candidate = config
        .bypass_headers
        .iter()
        .find_map(|hdr| req.headers().get(hdr.as_str()))
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string());

    if candidate.is_none() {
        if let Ok(bytes) = axum::body::to_bytes(req.into_body(), 4096).await {
            if let Ok(json_val) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                candidate = json_val
                    .get("secret")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string());
            } else if let Ok(text) = std::str::from_utf8(&bytes) {
                let trimmed = text.trim();
                if let Some(raw_val) = trimmed
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("secret="))
                {
                    let plus_decoded = raw_val.replace('+', " ");
                    let decoded = urlencoding::decode(&plus_decoded)
                        .map(std::borrow::Cow::into_owned)
                        .unwrap_or(plus_decoded);
                    candidate = Some(decoded.trim().to_string());
                } else if !trimmed.is_empty() {
                    candidate = Some(trimmed.to_string());
                }
            }
        }
    }

    let Some(cand) = candidate else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if !syathir_core::proxy::constant_time_eq_bytes(cand.as_bytes(), secret.as_bytes()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if secret
        .bytes()
        .any(|b| matches!(b, b';' | b'\r' | b'\n') || b < 0x20 || b == 0x7F)
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let secure_attr = if syathir_core::is_production_like() {
        "; Secure"
    } else {
        ""
    };
    let cookie_str = format!(
        "{}={}; Path=/; HttpOnly; SameSite=Lax{}",
        config.bypass_cookie_name, secret, secure_attr
    );
    Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, "/")
        .header(header::SET_COOKIE, cookie_str)
        .body(Body::empty())
        .unwrap_or_else(|_| (StatusCode::FOUND, "").into_response())
}

fn build_maintenance_response(payload: &MaintenancePayload, is_json: bool) -> Response {
    let retry_after = payload.retry.unwrap_or(60);
    let msg = if payload.message.trim().is_empty() {
        "Application is under maintenance. Please check back shortly."
    } else {
        &payload.message
    };

    let mut builder = Response::builder()
        .status(StatusCode::SERVICE_UNAVAILABLE)
        .header(header::RETRY_AFTER, retry_after.to_string());

    if is_json {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        let body_json = serde_json::json!({
            "message": msg,
            "retry_after": retry_after,
            "maintenance": true
        });
        builder
            .body(Body::from(body_json.to_string()))
            .unwrap_or_else(|_| {
                (StatusCode::SERVICE_UNAVAILABLE, "Under Maintenance").into_response()
            })
    } else {
        builder = builder.header(header::CONTENT_TYPE, "text/html; charset=utf-8");
        let safe_msg = crate::security::escape_html(msg);
        let html = format!(
            r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>Service Unavailable - Maintenance Mode</title>
    <style>
        body {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif; background: #0f172a; color: #f8fafc; display: flex; align-items: center; justify-content: center; height: 100vh; margin: 0; }}
        .card {{ background: #1e293b; padding: 2.5rem; border-radius: 1rem; box-shadow: 0 20px 25px -5px rgba(0, 0, 0, 0.5); max-width: 28rem; text-align: center; border: 1px solid #334155; }}
        h1 {{ font-size: 1.5rem; margin-bottom: 0.75rem; color: #38bdf8; }}
        p {{ color: #94a3b8; line-height: 1.5; margin-bottom: 1.5rem; }}
        .badge {{ display: inline-block; padding: 0.25rem 0.75rem; background: #334155; border-radius: 9999px; font-size: 0.875rem; color: #cbd5e1; }}
    </style>
</head>
<body>
    <div class="card">
        <h1>Under Maintenance</h1>
        <p>{safe_msg}</p>
        <span class="badge">HTTP 503 • Retry in {retry_after}s</span>
    </div>
</body>
</html>"#
        );
        builder.body(Body::from(html)).unwrap_or_else(|_| {
            (StatusCode::SERVICE_UNAVAILABLE, "Under Maintenance").into_response()
        })
    }
}

pub async fn maintenance_middleware(
    config: MaintenanceConfig,
    req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path();
    if config.bypass_paths.iter().any(|p| p == path) {
        return next.run(req).await;
    }

    let (is_down, payload) = load_maintenance_state(&config.down_file).await;
    if !is_down {
        return next.run(req).await;
    }

    let Some(payload) = &payload else {
        return Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header(header::RETRY_AFTER, "60")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"message":"Application under maintenance.","retry_after":60,"maintenance":true}"#,
            ))
            .unwrap_or_else(|_| (StatusCode::SERVICE_UNAVAILABLE, "Under Maintenance").into_response());
    };

    if let Some(secret) = payload.secret.as_deref().filter(|s| !s.is_empty()) {
        if req.method() == axum::http::Method::POST && req.uri().path() == "/_maintenance/bypass" {
            return handle_bypass_post(&config, secret, req).await;
        }
        if let Some(cookie_val) =
            crate::security::extract_cookie_value(req.headers(), &config.bypass_cookie_name)
        {
            if syathir_core::proxy::constant_time_eq_bytes(cookie_val.as_bytes(), secret.as_bytes())
            {
                return next.run(req).await;
            }
        }
        if let Some(hdr_val) = config
            .bypass_headers
            .iter()
            .find_map(|hdr| req.headers().get(hdr.as_str()))
            .and_then(|v| v.to_str().ok())
        {
            if syathir_core::proxy::constant_time_eq_bytes(hdr_val.as_bytes(), secret.as_bytes()) {
                return next.run(req).await;
            }
        }
    }

    let is_json = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/json") || v.contains("application/problem+json"));

    build_maintenance_response(payload, is_json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_maintenance_mode_lifecycle() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let down_file = tmp_dir.path().join("down.json");

        let config = MaintenanceConfig::new(&down_file);
        let cfg_clone = config.clone();

        let app = Router::new()
            .route("/", get(|| async { "Hello Live World!" }))
            .layer(axum::middleware::from_fn(move |req, next| {
                let cfg = cfg_clone.clone();
                async move { maintenance_middleware(cfg, req, next).await }
            }));

        let req = Request::builder().uri("/").body(Body::empty()).unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&bytes[..], b"Hello Live World!");

        let payload = MaintenancePayload {
            time: 1700000000,
            message: "Upgrading database".to_string(),
            retry: Some(120),
            secret: Some("super-secret-bypass".to_string()),
        };
        std::fs::write(&down_file, serde_json::to_string(&payload).unwrap()).unwrap();

        let req = Request::builder()
            .uri("/")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            res.headers()
                .get(header::RETRY_AFTER)
                .unwrap()
                .to_str()
                .unwrap(),
            "120"
        );
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["message"], "Upgrading database");

        // Raw URL path secret is no longer accepted by default (prevents leaking secrets into access logs / Referer)
        let req = Request::builder()
            .uri("/super-secret-bypass")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);

        // POST /_maintenance/bypass with JSON body sets HttpOnly bypass cookie
        let req = Request::builder()
            .method("POST")
            .uri("/_maintenance/bypass")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"secret":"super-secret-bypass"}"#))
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::FOUND);
        let cookie_header = res
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(cookie_header.contains("syathir_maintenance_bypass=super-secret-bypass"));

        // X-Maintenance-Bypass header bypasses maintenance mode
        let req = Request::builder()
            .uri("/")
            .header("X-Maintenance-Bypass", "super-secret-bypass")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        let req = Request::builder()
            .uri("/")
            .header("X-Syathir-Bypass", "super-secret-bypass")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        let req = Request::builder()
            .uri("/")
            .header(
                header::COOKIE,
                "syathir_maintenance_bypass=super-secret-bypass",
            )
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        std::fs::remove_file(&down_file).unwrap();
        let req = Request::builder().uri("/").body(Body::empty()).unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_maintenance_allowed_path_bypass_and_html_503_and_invalid_secret() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let down_file = tmp_dir.path().join("down.json");

        let payload = MaintenancePayload {
            time: 1700000000,
            message: "Scheduled <upgrade>".to_string(),
            retry: Some(45),
            secret: Some("top-secret-token".to_string()),
        };
        std::fs::write(&down_file, serde_json::to_string(&payload).unwrap()).unwrap();

        let config = MaintenanceConfig::new(&down_file);
        let cfg_clone = config.clone();

        let app = Router::new()
            .route("/", get(|| async { "ok" }))
            .route("/health", get(|| async { "healthy" }))
            .layer(axum::middleware::from_fn(move |req, next| {
                let cfg = cfg_clone.clone();
                async move { maintenance_middleware(cfg, req, next).await }
            }));

        // Allowed path (/health) bypasses maintenance mode even without secret.
        let req = Request::builder()
            .uri("/health")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&body[..], b"healthy");

        // Regular path without Accept: application/json returns HTML 503 + Retry-After + escaped message.
        let req = Request::builder().uri("/").body(Body::empty()).unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            res.headers()
                .get(header::RETRY_AFTER)
                .unwrap()
                .to_str()
                .unwrap(),
            "45"
        );
        let html = String::from_utf8(
            to_bytes(res.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("Scheduled &lt;upgrade&gt;"));
        assert!(!html.contains("<upgrade>"));

        // Wrong secret in header or cookie still returns 503.
        let req = Request::builder()
            .uri("/")
            .header("X-Maintenance-Bypass", "wrong-secret")
            .header(header::COOKIE, "syathir_maintenance_bypass=wrong-secret")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);

        // Wrong secret on POST /_maintenance/bypass returns 403 Forbidden.
        let req = Request::builder()
            .method("POST")
            .uri("/_maintenance/bypass")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"secret":"wrong-secret"}"#))
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn test_maintenance_bypass_cookie_in_second_http2_cookie_header() {
        let tmp_dir = tempfile::tempdir().unwrap();
        let down_file = tmp_dir.path().join("down.json");

        let payload = MaintenancePayload {
            time: 1700000000,
            message: "Upgrading".to_string(),
            retry: Some(60),
            secret: Some("multi-header-secret".to_string()),
        };
        std::fs::write(&down_file, serde_json::to_string(&payload).unwrap()).unwrap();

        let config = MaintenanceConfig::new(&down_file);
        let cfg_clone = config.clone();

        let app =
            Router::new()
                .route("/", get(|| async { "live" }))
                .layer(axum::middleware::from_fn(move |req, next| {
                    let cfg = cfg_clone.clone();
                    async move { maintenance_middleware(cfg, req, next).await }
                }));

        let req = Request::builder()
            .uri("/")
            .header(header::COOKIE, "session_id=abc123")
            .header(
                header::COOKIE,
                "syathir_maintenance_bypass=multi-header-secret",
            )
            .body(Body::empty())
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&body[..], b"live");
    }
}
