use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use syathir_core::Result;

/// Point-in-time snapshot rendered by the embedded Syathir Ops Dashboard.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OpsDashboardSnapshot {
    pub app_name: String,
    pub health_status: String,
    pub queue_pending: u64,
    pub queue_in_flight: u64,
    pub queue_failed: u64,
    pub circuit_breakers: Vec<OpsCircuitItem>,
    pub feature_flags: Vec<OpsFlagItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpsCircuitItem {
    pub name: String,
    pub state: String,
    pub failures: u64,
    pub rejected: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpsFlagItem {
    pub name: String,
    pub enabled: bool,
}

/// Application-supplied data source powering the embedded Ops Dashboard.
#[async_trait]
pub trait OpsDashboardProvider: Send + Sync {
    async fn snapshot(&self) -> Result<OpsDashboardSnapshot>;

    async fn retry_failed_jobs(&self) -> Result<u64> {
        Ok(0)
    }
}

/// Security and presentation settings for [`ops_dashboard_router`].
#[derive(Clone)]
pub struct OpsDashboardConfig {
    bearer_token: String,
    title: String,
}

impl OpsDashboardConfig {
    /// Creates a protected Ops Dashboard config. Requests must supply
    /// `Authorization: Bearer <token>`. Empty tokens fail closed (401).
    pub fn new(bearer_token: impl Into<String>) -> Self {
        Self {
            bearer_token: bearer_token.into(),
            title: "Syathir Ops Dashboard".to_string(),
        }
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }
}

#[derive(Clone)]
struct OpsUiState {
    config: OpsDashboardConfig,
    provider: Arc<dyn OpsDashboardProvider>,
}

fn verify_bearer(headers: &HeaderMap, expected: &str) -> bool {
    use sha2::{Digest, Sha256};
    let expected = expected.trim();
    if expected.is_empty() {
        return false;
    }
    let Some(raw) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Some(token) = raw.strip_prefix("Bearer ").map(str::trim) else {
        return false;
    };
    // Compare fixed 32-byte SHA-256 digests in constant time to prevent length timing leaks.
    let a = Sha256::digest(token.as_bytes());
    let b = Sha256::digest(expected.as_bytes());
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn ops_security_headers() -> [(axum::http::header::HeaderName, &'static str); 3] {
    [
        (axum::http::header::CACHE_CONTROL, "no-store"),
        (axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (axum::http::header::X_FRAME_OPTIONS, "DENY"),
    ]
}

async fn ui_index(State(st): State<OpsUiState>, headers: HeaderMap) -> impl IntoResponse {
    if !verify_bearer(&headers, &st.config.bearer_token) {
        return (
            StatusCode::UNAUTHORIZED,
            ops_security_headers(),
            Html("Unauthorized".to_string()),
        )
            .into_response();
    }
    let title = st
        .config
        .title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let html = format!(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>{title}</title>
<style>
body{{font-family:system-ui,sans-serif;background:#0f172a;color:#e2e8f0;margin:0;padding:24px}}
.grid{{display:grid;grid-template-columns:repeat(auto-fit,minmax(220px,1fr));gap:16px;margin-top:16px}}
.card{{background:#1e293b;border:1px solid #334155;border-radius:10px;padding:16px}}
h1{{margin:0 0 8px 0;font-size:1.4rem}} h2{{margin:0 0 8px 0;font-size:1rem;color:#94a3b8}}
.val{{font-size:1.8rem;font-weight:700}}
</style></head>
<body><h1>{title}</h1><p>Endpoints: <code>GET ./snapshot</code> | <code>POST ./dlq/retry</code></p>
<div class="grid"><div class="card"><h2>Status</h2><div class="val">Protected Ops UI</div></div></div>
</body></html>"#
    );
    (StatusCode::OK, ops_security_headers(), Html(html)).into_response()
}

async fn ui_snapshot(State(st): State<OpsUiState>, headers: HeaderMap) -> impl IntoResponse {
    if !verify_bearer(&headers, &st.config.bearer_token) {
        return (
            StatusCode::UNAUTHORIZED,
            ops_security_headers(),
            Json(serde_json::json!({ "error": "unauthorized" })),
        )
            .into_response();
    }
    match st.provider.snapshot().await {
        Ok(snap) => (StatusCode::OK, ops_security_headers(), Json(snap)).into_response(),
        Err(e) => {
            tracing::error!(error = %e, "OpsDashboardProvider::snapshot failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                ops_security_headers(),
                Json(serde_json::json!({ "error": "internal server error" })),
            )
                .into_response()
        }
    }
}

async fn ui_retry_dlq(State(st): State<OpsUiState>, headers: HeaderMap) -> impl IntoResponse {
    if !verify_bearer(&headers, &st.config.bearer_token) {
        return (
            StatusCode::UNAUTHORIZED,
            ops_security_headers(),
            Json(serde_json::json!({ "error": "unauthorized" })),
        )
            .into_response();
    }
    match st.provider.retry_failed_jobs().await {
        Ok(retried) => (
            StatusCode::OK,
            ops_security_headers(),
            Json(serde_json::json!({ "retried": retried })),
        )
            .into_response(),
        Err(e) => {
            tracing::error!(error = %e, "OpsDashboardProvider::retry_failed_jobs failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                ops_security_headers(),
                Json(serde_json::json!({ "error": "internal server error" })),
            )
                .into_response()
        }
    }
}

/// Mounts the protected embedded Ops Dashboard (`GET /`, `GET /snapshot`, `POST /dlq/retry`).
pub fn ops_dashboard_router(
    config: OpsDashboardConfig,
    provider: Arc<dyn OpsDashboardProvider>,
) -> Router {
    let state = OpsUiState { config, provider };
    Router::new()
        .route("/", get(ui_index))
        .route("/snapshot", get(ui_snapshot))
        .route("/dlq/retry", post(ui_retry_dlq))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    struct DummyProvider;
    #[async_trait]
    impl OpsDashboardProvider for DummyProvider {
        async fn snapshot(&self) -> Result<OpsDashboardSnapshot> {
            Ok(OpsDashboardSnapshot {
                app_name: "erp".into(),
                health_status: "ok".into(),
                queue_pending: 12,
                queue_in_flight: 3,
                queue_failed: 2,
                circuit_breakers: vec![OpsCircuitItem {
                    name: "midtrans".into(),
                    state: "closed".into(),
                    failures: 0,
                    rejected: 0,
                }],
                feature_flags: vec![OpsFlagItem {
                    name: "dark_mode".into(),
                    enabled: true,
                }],
            })
        }

        async fn retry_failed_jobs(&self) -> Result<u64> {
            Ok(2)
        }
    }

    #[tokio::test]
    async fn ops_dashboard_fails_closed_without_valid_bearer_and_serves_snapshot() {
        let router = ops_dashboard_router(
            OpsDashboardConfig::new("super-secret-ops-token"),
            Arc::new(DummyProvider),
        );

        // Missing header -> 401 with security headers.
        let r0 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/snapshot")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r0.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            r0.headers().get(axum::http::header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert_eq!(
            r0.headers()
                .get(axum::http::header::X_FRAME_OPTIONS)
                .unwrap(),
            "DENY"
        );

        // Whitespace-padded expected token in config must still match trimmed Bearer token.
        let padded_router = ops_dashboard_router(
            OpsDashboardConfig::new("  super-secret-ops-token\n"),
            Arc::new(DummyProvider),
        );
        let r_pad = padded_router
            .oneshot(
                Request::builder()
                    .uri("/snapshot")
                    .header("authorization", "Bearer super-secret-ops-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_pad.status(), StatusCode::OK);

        // Wrong token -> 401.
        let r1 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/snapshot")
                    .header("authorization", "Bearer wrong")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::UNAUTHORIZED);

        // Valid token -> 200 JSON snapshot.
        let r2 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/snapshot")
                    .header("authorization", "Bearer super-secret-ops-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);

        // POST /dlq/retry -> 200 with retried count.
        let r3 = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/dlq/retry")
                    .header("authorization", "Bearer super-secret-ops-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::OK);
    }
}
