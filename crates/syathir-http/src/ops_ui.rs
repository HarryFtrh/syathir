//! Embedded operational dashboard (`GET /`, `GET /snapshot`, `POST /dlq/retry`) for live
//! queue depth, dead-letter queue retry, circuit-breaker state, and feature flags.
//!
//! Unlike [`crate::ops::ops_router`] — which serves core runtime actuator endpoints
//! (`/ui`, `/info`, `/env`, `/health`, `/routes`) — [`ops_dashboard_router`] is backed by an
//! application-supplied [`OpsDashboardProvider`] for live operational telemetry and actions.
//!
//! The two routers compose cleanly without overlapping by mounting them under distinct prefixes
//! and sharing credentials via [`OpsDashboardConfig::from_ops_config`]:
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
//! Authentication and defensive security headers (`Cache-Control: no-store`,
//! `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`) are shared directly with
//! [`crate::ops`].

use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use syathir_core::Result;

use crate::ops::{ops_security_headers, verify_ops_bearer_token, OpsConfig};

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

    /// Creates an [`OpsDashboardConfig`] reusing the bearer token configured on an [`OpsConfig`].
    ///
    /// When `cfg.bearer_token` is `None`, the resulting dashboard config uses an empty token and
    /// fails closed (`401 Unauthorized`).
    pub fn from_ops_config(cfg: &OpsConfig) -> Self {
        Self::new(cfg.bearer_token.as_deref().unwrap_or_default())
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }
}

impl From<&OpsConfig> for OpsDashboardConfig {
    fn from(cfg: &OpsConfig) -> Self {
        Self::from_ops_config(cfg)
    }
}

#[derive(Clone)]
struct OpsUiState {
    config: OpsDashboardConfig,
    provider: Arc<dyn OpsDashboardProvider>,
}

async fn ui_index(State(st): State<OpsUiState>, headers: HeaderMap) -> impl IntoResponse {
    if !verify_ops_bearer_token(&headers, Some(st.config.bearer_token.as_str())) {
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
    if !verify_ops_bearer_token(&headers, Some(st.config.bearer_token.as_str())) {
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
    if !verify_ops_bearer_token(&headers, Some(st.config.bearer_token.as_str())) {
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
///
/// Composes alongside [`crate::ops::ops_router`] without route overlap when mounted under its own
/// prefix (e.g. `/_ops/dashboard`). Use [`OpsDashboardConfig::from_ops_config`] to share the same
/// bearer token as [`OpsConfig`].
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

    struct FailingProvider;
    #[async_trait]
    impl OpsDashboardProvider for FailingProvider {
        async fn snapshot(&self) -> Result<OpsDashboardSnapshot> {
            Err(syathir_core::SyathirError::Internal("snapshot boom".into()))
        }

        async fn retry_failed_jobs(&self) -> Result<u64> {
            Err(syathir_core::SyathirError::Internal("retry boom".into()))
        }
    }

    fn assert_security_headers(headers: &HeaderMap) {
        assert_eq!(
            headers.get(axum::http::header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert_eq!(
            headers
                .get(axum::http::header::X_CONTENT_TYPE_OPTIONS)
                .unwrap(),
            "nosniff"
        );
        assert_eq!(
            headers.get(axum::http::header::X_FRAME_OPTIONS).unwrap(),
            "DENY"
        );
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
        assert_security_headers(r0.headers());

        // Whitespace-padded expected token in config must still match trimmed Bearer token.
        let padded_router = ops_dashboard_router(
            OpsDashboardConfig::new("  super-secret-ops-token\n"),
            Arc::new(DummyProvider),
        );
        let r_pad = padded_router
            .oneshot(
                Request::builder()
                    .uri("/snapshot")
                    .header("authorization", "Bearer   super-secret-ops-token  ")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_pad.status(), StatusCode::OK);
        assert_security_headers(r_pad.headers());

        // Wrong token -> 401 with security headers.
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
        assert_security_headers(r1.headers());

        // Valid token -> 200 HTML index with security headers.
        let r_idx = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("authorization", "Bearer super-secret-ops-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_idx.status(), StatusCode::OK);
        assert_security_headers(r_idx.headers());

        // Valid token -> 200 JSON snapshot with security headers.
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
        assert_security_headers(r2.headers());

        // POST /dlq/retry -> 200 with retried count and security headers.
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
        assert_security_headers(r3.headers());
    }

    #[tokio::test]
    async fn ops_dashboard_applies_security_headers_on_500() {
        let router = ops_dashboard_router(
            OpsDashboardConfig::new("super-secret-ops-token"),
            Arc::new(FailingProvider),
        );

        let snap_err = router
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
        assert_eq!(snap_err.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_security_headers(snap_err.headers());

        let retry_err = router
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
        assert_eq!(retry_err.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_security_headers(retry_err.headers());
    }

    #[tokio::test]
    async fn ops_dashboard_composes_with_ops_router_via_from_ops_config() {
        let ops_cfg = OpsConfig::new().with_bearer_token("  shared-ops-token\n");
        let dash_cfg = OpsDashboardConfig::from(&ops_cfg);
        let app = Router::new()
            .nest("/_ops", crate::ops::ops_router(ops_cfg))
            .nest(
                "/_ops/dashboard",
                ops_dashboard_router(dash_cfg, Arc::new(DummyProvider)),
            );

        let info_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/_ops/info")
                    .header("authorization", "Bearer shared-ops-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(info_res.status(), StatusCode::OK);
        assert_security_headers(info_res.headers());

        let dash_res = app
            .oneshot(
                Request::builder()
                    .uri("/_ops/dashboard/snapshot")
                    .header("authorization", "Bearer shared-ops-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(dash_res.status(), StatusCode::OK);
        assert_security_headers(dash_res.headers());

        // Empty OpsConfig bearer_token fails closed in OpsDashboardConfig::from_ops_config.
        let mut empty_ops = OpsConfig::new();
        empty_ops.bearer_token = None;
        let closed_dash = ops_dashboard_router(
            OpsDashboardConfig::from_ops_config(&empty_ops),
            Arc::new(DummyProvider),
        );
        let closed_res = closed_dash
            .oneshot(
                Request::builder()
                    .uri("/snapshot")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(closed_res.status(), StatusCode::UNAUTHORIZED);
        assert_security_headers(closed_res.headers());
    }
}
