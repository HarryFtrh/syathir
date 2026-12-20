use std::path::PathBuf;
use axum::{
    body::Body,
    extract::Request,
    http::{header, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};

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
            bypass_headers: vec!["Syathir-Bypass".to_string(), "X-Syathir-Bypass".to_string()],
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

fn cookie_matches_secret(cookie_header: &str, cookie_name: &str, secret: &str) -> bool {
    for part in cookie_header.split(';') {
        let part = part.trim();
        if let Some((name, val)) = part.split_once('=') {
            if name.trim() == cookie_name
                && syathir_core::proxy::constant_time_eq_bytes(val.trim().as_bytes(), secret.as_bytes())
            {
                return true;
            }
        }
    }
    false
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

    if !tokio::fs::try_exists(&config.down_file).await.unwrap_or(false) {
        return next.run(req).await;
    }

    let payload: Option<MaintenancePayload> = tokio::fs::read_to_string(&config.down_file)
        .await
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());

    if let Some(payload) = &payload {
        if let Some(secret) = &payload.secret {
            if !secret.is_empty() {

                let current_path = req.uri().path().trim_start_matches('/');
                if syathir_core::proxy::constant_time_eq_bytes(
                    current_path.as_bytes(),
                    secret.as_bytes(),
                ) {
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
                    return Response::builder()
                        .status(StatusCode::FOUND)
                        .header(header::LOCATION, "/")
                        .header(header::SET_COOKIE, cookie_str)
                        .body(Body::empty())
                        .unwrap_or_else(|_| (StatusCode::FOUND, "").into_response());
                }

                if let Some(cookie_val) = req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok()) {
                    if cookie_matches_secret(cookie_val, &config.bypass_cookie_name, secret) {
                        return next.run(req).await;
                    }
                }

                if let Some(hdr_val) = config
                    .bypass_headers
                    .iter()
                    .find_map(|hdr| req.headers().get(hdr.as_str()))
                    .and_then(|v| v.to_str().ok())
                {
                    if syathir_core::proxy::constant_time_eq_bytes(
                        hdr_val.as_bytes(),
                        secret.as_bytes(),
                    ) {
                        return next.run(req).await;
                    }
                }
            }
        }

        let retry_after = payload.retry.unwrap_or(60);
        let msg = if payload.message.trim().is_empty() {
            "Application is under maintenance. Please check back shortly."
        } else {
            &payload.message
        };

        let is_json = req
            .headers()
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.contains("application/json") || v.contains("application/problem+json"))
            .unwrap_or(false);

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
                .unwrap_or_else(|_| (StatusCode::SERVICE_UNAVAILABLE, "Under Maintenance").into_response())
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
        <p>{}</p>
        <span class="badge">HTTP 503 • Retry in {}s</span>
    </div>
</body>
</html>"#,
                safe_msg, retry_after
            );
            builder
                .body(Body::from(html))
                .unwrap_or_else(|_| (StatusCode::SERVICE_UNAVAILABLE, "Under Maintenance").into_response())
        }
    } else {
        Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header(header::RETRY_AFTER, "60")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"message":"Application under maintenance.","retry_after":60,"maintenance":true}"#,
            ))
            .unwrap_or_else(|_| (StatusCode::SERVICE_UNAVAILABLE, "Under Maintenance").into_response())
    }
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
            res.headers().get(header::RETRY_AFTER).unwrap().to_str().unwrap(),
            "120"
        );
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["message"], "Upgrading database");

        let req = Request::builder()
            .uri("/super-secret-bypass")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::FOUND);
        let cookie_header = res.headers().get(header::SET_COOKIE).unwrap().to_str().unwrap();
        assert!(cookie_header.contains("syathir_maintenance_bypass=super-secret-bypass"));

        let req = Request::builder()
            .uri("/")
            .header("X-Syathir-Bypass", "super-secret-bypass")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        let req = Request::builder()
            .uri("/")
            .header(header::COOKIE, "syathir_maintenance_bypass=super-secret-bypass")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        std::fs::remove_file(&down_file).unwrap();
        let req = Request::builder().uri("/").body(Body::empty()).unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }
}
