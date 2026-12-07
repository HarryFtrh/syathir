//! Application Maintenance Mode (HTTP 503 with secret bypass).
//!
//! Provides enterprise zero-downtime maintenance support conforming to
//! RFC 7231 (HTTP 503 Service Unavailable with Retry-After header) and
//! URL cookie-based secret bypass.

use std::path::PathBuf;
use axum::{
    body::Body,
    extract::Request,
    http::{header, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};

/// Payload structure written by `syathir down` into `storage/down.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MaintenancePayload {
    /// Unix timestamp when maintenance was activated
    pub time: u64,
    /// Human-readable maintenance message displayed to visitors
    pub message: String,
    /// Estimated downtime in seconds sent in Retry-After header
    pub retry: Option<u64>,
    /// Secret bypass token (bypasses 503 when visited or sent via header)
    pub secret: Option<String>,
}

/// Configuration for application maintenance mode middleware.
#[derive(Clone, Debug)]
pub struct MaintenanceConfig {
    /// Path to down descriptor file (default: "storage/down.json")
    pub down_file: PathBuf,
    /// Cookie name for storing secret bypass session (default: "syathir_maintenance_bypass")
    pub bypass_cookie_name: String,
}

impl Default for MaintenanceConfig {
    fn default() -> Self {
        Self {
            down_file: PathBuf::from("storage/down.json"),
            bypass_cookie_name: "syathir_maintenance_bypass".to_string(),
        }
    }
}

impl MaintenanceConfig {
    /// Create new maintenance config with custom file path.
    pub fn new(down_file: impl Into<PathBuf>) -> Self {
        Self {
            down_file: down_file.into(),
            bypass_cookie_name: "syathir_maintenance_bypass".to_string(),
        }
    }

    /// Set custom bypass cookie name.
    pub fn with_cookie_name(mut self, name: impl Into<String>) -> Self {
        self.bypass_cookie_name = name.into();
        self
    }
}

fn ct_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn cookie_matches_secret(cookie_header: &str, cookie_name: &str, secret: &str) -> bool {
    for part in cookie_header.split(';') {
        let part = part.trim();
        if let Some((name, val)) = part.split_once('=') {
            if name.trim() == cookie_name && ct_eq(val.trim(), secret) {
                return true;
            }
        }
    }
    false
}

/// Axum middleware intercepting requests when application is in maintenance mode.
pub async fn maintenance_middleware(
    config: MaintenanceConfig,
    req: Request,
    next: Next,
) -> Response {
    // Always keep Kubernetes/proxy liveness probes responsive during maintenance.
    if matches!(req.uri().path(), "/healthz" | "/health/live") {
        return next.run(req).await;
    }

    if !config.down_file.exists() {
        return next.run(req).await;
    }

    let payload: Option<MaintenancePayload> = tokio::fs::read_to_string(&config.down_file)
        .await
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());

    if let Some(payload) = &payload {
        if let Some(secret) = &payload.secret {
            if !secret.is_empty() {
                // Check if request path matches /<secret> to grant bypass cookie
                let current_path = req.uri().path().trim_start_matches('/');
                if ct_eq(current_path, secret) {
                    let secure_attr = if syathir_core::is_production() {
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

                // Check Cookie header (exact cookie pair + constant-time compare)
                if let Some(cookie_val) = req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok()) {
                    if cookie_matches_secret(cookie_val, &config.bypass_cookie_name, secret) {
                        return next.run(req).await;
                    }
                }

                // Check custom header Syathir-Bypass or X-Syathir-Bypass
                if let Some(hdr_val) = req
                    .headers()
                    .get("Syathir-Bypass")
                    .or_else(|| req.headers().get("X-Syathir-Bypass"))
                    .and_then(|v| v.to_str().ok())
                {
                    if ct_eq(hdr_val, secret) {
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
            let safe_msg = msg
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
                .replace('\'', "&#39;");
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

        // 1. Normal request passes
        let req = Request::builder().uri("/").body(Body::empty()).unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&bytes[..], b"Hello Live World!");

        // 2. Put app down
        let payload = MaintenancePayload {
            time: 1700000000,
            message: "Upgrading database".to_string(),
            retry: Some(120),
            secret: Some("super-secret-bypass".to_string()),
        };
        std::fs::write(&down_file, serde_json::to_string(&payload).unwrap()).unwrap();

        // 3. Request without bypass receives HTTP 503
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

        // 4. Secret URL visit sets cookie and redirects
        let req = Request::builder()
            .uri("/super-secret-bypass")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::FOUND);
        let cookie_header = res.headers().get(header::SET_COOKIE).unwrap().to_str().unwrap();
        assert!(cookie_header.contains("syathir_maintenance_bypass=super-secret-bypass"));

        // 5. Request with secret bypass header passes through
        let req = Request::builder()
            .uri("/")
            .header("X-Syathir-Bypass", "super-secret-bypass")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        // 6. Request with bypass cookie passes through
        let req = Request::builder()
            .uri("/")
            .header(header::COOKIE, "syathir_maintenance_bypass=super-secret-bypass")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        // 7. Put app back up (remove file)
        std::fs::remove_file(&down_file).unwrap();
        let req = Request::builder().uri("/").body(Body::empty()).unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }
}
